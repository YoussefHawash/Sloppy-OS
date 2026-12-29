//! Space: live satellites on a globe, the night sky from where you are, and the next
//! rocket launches.
//!
//! sky.rs has the maths, scene.rs draws the globe and the sky on a thread of its own,
//! data.rs downloads orbits and launches (only while the page is open) and keeps them.
//! Nothing runs while the page is closed or the screen is off.
//!
//! The place is Cairo unless ~/.config/assistant/space.json says otherwise:
//! `{"name": "Aswan", "lat": 24.09, "lon": 32.9}`.

mod data;
mod paint;
mod scene;
mod sky;

use crate::modules::fetch;
use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow, SpaceFact, SpaceLabel, SpaceLaunch, SpacePass, SpaceSight, SpaceState};
use data::{BRIGHT, GROUPS, Launch, STATIONS};
use scene::{Frame, Pick, Scene};
use serde::Deserialize;
use sky::{Body, ISS, Place, Sat, Shared, TIANGONG, az_alt, clock, compass, date};
use slint::{Color, ComponentHandle, Image, Model as _, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const RATES: [f64; 3] = [1.0, 60.0, 600.0];
const DAY: f64 = 86400.0;
/// The slider covers this long before and after now.
const SLIDE: f64 = 12.0 * 3600.0;
/// After a failed download, wait this long before trying again without being asked.
const RETRY: f64 = 900.0;

/// Something worth looking at tonight.
struct Sight {
    pick: Pick,
    time: f64,
    az: f64,
    alt: f64,
}

#[derive(Default)]
struct Model {
    group: usize,
    /// Orbits by group, with when they were downloaded.
    orbits: HashMap<usize, (Arc<Vec<Sat>>, f64)>,
    /// What is being downloaded, and when something last failed.
    loading: bool,
    failed: f64,
    planned: f64,
    planning: bool,
    sights: Vec<Sight>,
    launches: Vec<Launch>,
    launches_at: f64,
    launches_loading: bool,
    launches_failed: f64,
    /// Where the finger went down, where it was last, and whether it has moved.
    finger: Option<((f64, f64), (f64, f64), bool)>,
}

thread_local! {
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static SCREEN: RefCell<Option<Rc<ScreenPower>>> = const { RefCell::new(None) };
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
    static LABELS: Rc<VecModel<SpaceLabel>> = Rc::new(VecModel::default());
}
static SCENE: OnceLock<Arc<Scene>> = OnceLock::new();
static PLACE_NAME: OnceLock<String> = OnceLock::new();
/// Bumped whenever another satellite is chosen, so that old pass searches stop.
static CHOICE: AtomicU64 = AtomicU64::new(0);

fn scene() -> &'static Arc<Scene> {
    SCENE.get().expect("space::init ran")
}
fn place_name() -> &'static str {
    PLACE_NAME.get().map_or("", String::as_str)
}
fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}
fn with_state(f: impl FnOnce(&SpaceState)) {
    if let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) {
        f(&ui.global::<SpaceState>());
    }
}
fn post(f: impl FnOnce() + Send + 'static) {
    let _ = slint::invoke_from_event_loop(f);
}
fn rows<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn load_place() -> (String, Place) {
    #[derive(Deserialize)]
    struct Config {
        name: String,
        lat: f64,
        lon: f64,
    }
    let path = crate::settings::config_dir().join("space.json");
    let read = std::fs::read_to_string(&path).ok().and_then(|t| {
        serde_json::from_str::<Config>(&t).map_err(|e| eprintln!("space: {}: {e}", path.display())).ok()
    });
    match read.filter(|c| (-89.0..=89.0).contains(&c.lat) && (-180.0..=180.0).contains(&c.lon)) {
        Some(c) => (c.name, Place::new(c.lat, c.lon)),
        None => ("Cairo".into(), Place::new(30.0444, 31.2357)),
    }
}

// ---------------------------------------------------------------- frames

fn show_frame(f: Frame) {
    with_state(|st| {
        // A frame of the other tab, drawn just before the switch.
        if f.sky != (st.get_tab() == 1) || st.get_tab() == 2 {
            return;
        }
        st.set_picture(Image::from_rgb8(f.picture));
        LABELS.with(|m| {
            let n = f.labels.len();
            for (i, l) in f.labels.into_iter().enumerate() {
                let l = SpaceLabel {
                    x: l.x,
                    y: l.y,
                    text: l.text.into(),
                    tone: Color::from_rgb_u8(l.color[0], l.color[1], l.color[2]),
                    strong: l.strong,
                    centre: l.centre,
                };
                if i >= m.row_count() {
                    m.push(l);
                } else if m.row_data(i).as_ref() != Some(&l) {
                    m.set_row_data(i, l);
                }
            }
            while m.row_count() > n {
                m.remove(m.row_count() - 1);
            }
        });
        st.set_time(format!("{}, {}", date(f.time), clock(f.time)).into());
        if let Some(facts) = f.facts {
            let old = st.get_facts();
            for (i, (name, value)) in facts.iter().enumerate() {
                let row = SpaceFact { name: (*name).into(), value: value.as_str().into() };
                if i < old.row_count() && old.row_data(i).as_ref() != Some(&row) {
                    old.set_row_data(i, row);
                }
            }
            if old.row_count() != facts.len() {
                st.set_facts(rows(facts.into_iter().map(|(n, v)| SpaceFact { name: n.into(), value: v.into() }).collect()));
            }
        }
        let (name, text) = f.what.unwrap_or_default();
        st.set_what_name(name.into());
        st.set_what_text(text.into());
    });
    scene().taken();
}

// ---------------------------------------------------------------- satellites

fn select_group(g: usize) {
    let g = g.min(GROUPS.len() - 1);
    model(|m| m.group = g);
    with_state(|st| {
        st.set_group(g as i32);
        st.set_count(Default::default());
    });
    choose(None);
    scene().change(|v| {
        v.zoom_to = GROUPS[g].zoom;
        v.sats = Default::default();
    });
    load_orbits(true);
}

/// Shows the open group, downloading it first if needed. `asked`: even just after a failure.
fn load_orbits(asked: bool) {
    let now = sky::now();
    let (g, have) = model(|m| (m.group, m.orbits.get(&m.group).cloned()));
    if let Some((sats, at)) = &have {
        show_orbits(g, sats);
        if now - at < data::ORBITS_LAST {
            return;
        }
    }
    if model(|m| m.loading || (!asked && now - m.failed < RETRY)) {
        return;
    }
    model(|m| m.loading = true);
    if have.is_none() {
        with_state(|st| {
            st.set_status("Loading orbits…".into());
            st.set_failed(false);
        });
    }
    std::thread::spawn(move || {
        let r = data::orbits(g);
        post(move || {
            let current = model(|m| {
                m.loading = false;
                m.group == g
            });
            match r {
                Ok((sats, at)) => {
                    // An old copy because the download failed: don't ask again right away.
                    model(|m| {
                        if sky::now() - at > data::ORBITS_LAST {
                            m.failed = sky::now();
                        }
                        // Starlink alone takes a few MB: keep only the small ones.
                        let group = m.group;
                        m.orbits.retain(|k, _| *k == group || *k == BRIGHT || *k == STATIONS);
                        m.orbits.insert(g, (sats.clone(), at));
                    });
                    if current {
                        show_orbits(g, &sats);
                    }
                }
                Err(e) => {
                    model(|m| m.failed = sky::now());
                    if current {
                        with_state(|st| {
                            st.set_status(e.as_str().into());
                            st.set_failed(true);
                        });
                    }
                }
            }
            if !current {
                load_orbits(true); // another group was picked meanwhile
            }
        });
    });
}

fn show_orbits(g: usize, sats: &Arc<Vec<Sat>>) {
    if scene().read(|v| Arc::ptr_eq(&v.sats, sats)) {
        return;
    }
    scene().change(|v| v.sats = sats.clone());
    with_state(|st| {
        st.set_status(Default::default());
        st.set_failed(false);
        st.set_count(format!("{} satellites", scene::thousands(sats.len() as f64)).into());
    });
    if (g == STATIONS || g == BRIGHT) && scene().read(|v| v.chosen.is_none()) {
        choose(sats.iter().find(|s| s.id == ISS).map(|s| s.id));
    }
}

fn pass_row(p: &sky::Pass) -> SpacePass {
    let (from, to, az, top) = p.seen.map_or((p.rise, p.set, p.az, p.top), |s| (s.from, s.to, s.az, s.top));
    SpacePass {
        when: format!("{}, {}", date(from), clock(from)).into(),
        detail: format!("{:.0} min, from {}, up to {top:.0}° high", ((to - from) / 60.0).max(1.0), compass(az)).into(),
        visible: p.seen.is_some(),
    }
}

fn choose(id: Option<u64>) {
    let choice = CHOICE.fetch_add(1, Ordering::SeqCst) + 1;
    scene().change(|v| v.chosen = id);
    let sats = scene().read(|v| v.sats.clone());
    let i = id.and_then(|id| sats.iter().position(|s| s.id == id));
    with_state(|st| {
        st.set_chosen(i.map(|i| sats[i].name.as_str()).unwrap_or("").into());
        st.set_facts(Default::default());
        st.set_passes(Default::default());
        st.set_pass_note(if i.is_some() { "Working out when it passes…" } else { "" }.into());
    });
    let Some(i) = i else { return };
    std::thread::spawn(move || {
        let s = &sats[i];
        let from = sky::now();
        let go = || CHOICE.load(Ordering::SeqCst) == choice;
        let all = sky::passes(s, &scene().place, from, from + 10.0 * DAY, 10.0, &go);
        // The next one you can see goes first, then whatever comes next.
        let seen = all.iter().find(|p| p.seen.is_some_and(|s| s.top >= 20.0)).or(all.iter().find(|p| p.seen.is_some()));
        let mut list: Vec<SpacePass> = seen.iter().map(|p| pass_row(p)).collect();
        list.extend(all.iter().filter(|p| seen.is_none_or(|s| s.rise != p.rise)).take(4 - list.len()).map(pass_row));
        let note = match () {
            _ if s.period > 600.0 => "It is too high and slow to have passes. It stays up for hours, or never sets.",
            _ if all.is_empty() => "It doesn't rise far above your horizon in the next 10 days.",
            _ if seen.is_none() => "You can't see it in the next 10 days: it passes in daylight or in Earth's shadow.",
            _ => "",
        };
        if go() {
            post(move || {
                if CHOICE.load(Ordering::SeqCst) == choice {
                    with_state(|st| {
                        st.set_passes(rows(list));
                        st.set_pass_note(note.into());
                    });
                }
            });
        }
    });
}

// ---------------------------------------------------------------- night sky

/// Works out tonight: when it is dark, where the planets are and which satellites to look for.
fn plan() {
    let now = sky::now();
    if model(|m| m.planning || now - m.planned < 1800.0) {
        return;
    }
    model(|m| m.planning = true);
    std::thread::spawn(move || {
        let place = &scene().place;
        let night = sky::night(place, now);
        let darkness = match night {
            None => "It doesn't get dark at this time of year.".to_string(),
            Some((a, b)) if a - now < 60.0 => format!("Dark until {}.", clock(b)),
            Some((a, b)) => format!("Dark from {} until {}.", clock(a), clock(b)),
        };
        let (from, to) = night.unwrap_or((now, now));
        // For each planet, the moment of the night when it stands highest.
        let mut sights = Vec::new();
        let mut planets = Vec::new();
        for b in [Body::Moon, Body::Venus, Body::Jupiter, Body::Mars, Body::Saturn] {
            let mut best: Option<Sight> = None;
            let mut t = from;
            while t < to {
                let (az, alt) = az_alt(b.look(t, &place.view(t)));
                if alt > 8.0 && best.as_ref().is_none_or(|s| alt > s.alt) {
                    best = Some(Sight { pick: Pick::Body(b), time: t, az, alt });
                }
                t += 600.0;
            }
            if let Some(s) = best {
                planets.push(SpaceSight { name: b.name().into(), time: clock(s.time).into(), detail: format!("Highest in the {}, {:.0}° up", compass(s.az), s.alt).into() });
                sights.push(s);
            }
        }
        post(move || {
            with_state(|st| {
                st.set_darkness(darkness.into());
                st.set_planets(rows(planets));
                st.set_sights(Default::default());
                st.set_sight_note("Looking for bright satellites…".into());
            })
        });

        let (stations, bright) = (data::orbits(STATIONS), data::orbits(BRIGHT));
        let problem = stations.as_ref().err().or(bright.as_ref().err()).cloned();
        let special = [ISS, TIANGONG];
        let mut all: Vec<Shared> = Vec::new();
        if let Ok((s, _)) = &stations {
            all.extend((0..s.len()).filter(|i| special.contains(&s[*i].id)).map(|i| Shared(s.clone(), i)));
        }
        if let Ok((s, _)) = &bright {
            all.extend((0..s.len()).filter(|i| !special.contains(&s[*i].id)).map(|i| Shared(s.clone(), i)));
        }
        let mut found = Vec::new();
        for s in &all {
            let s = s.sat();
            for p in sky::passes(s, place, from, to, 20.0, &|| true) {
                let Some(seen) = p.seen.filter(|x| x.top > 35.0 || special.contains(&s.id)) else { continue };
                // The stations are by far the brightest; spent rockets are the dullest.
                let bonus = if special.contains(&s.id) { 200.0 } else if s.name.contains("rocket body") { -25.0 } else { 0.0 };
                found.push((seen.top + bonus, seen, s));
            }
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        found.truncate(6);
        found.sort_by(|a, b| a.1.from.total_cmp(&b.1.from));
        let mut list = Vec::new();
        for (_, seen, s) in &found {
            let mid = (seen.from + seen.to) / 2.0;
            let Some((p, _)) = s.at(mid) else { continue };
            let (az, alt) = az_alt(place.view(mid).pos(p));
            list.push(SpaceSight { name: s.name.as_str().into(), time: clock(seen.from).into(), detail: format!("From {}, up to {:.0}° high", compass(seen.az), seen.top).into() });
            sights.push(Sight { pick: Pick::Sat(s.id), time: mid, az, alt });
        }
        let note = match problem {
            Some(e) if list.is_empty() => e,
            _ if list.is_empty() => "No bright passes tonight.".into(),
            _ => String::new(),
        };
        let failed = stations.is_err() || bright.is_err();
        post(move || {
            model(|m| {
                m.planning = false;
                m.planned = if failed { sky::now() - 1800.0 + RETRY } else { sky::now() };
                m.sights = sights;
                for (g, r) in [(STATIONS, stations), (BRIGHT, bright)] {
                    if let Ok(r) = r {
                        m.orbits.entry(g).or_insert(r);
                    }
                }
            });
            scene().change(|v| v.bright = Arc::new(all));
            with_state(|st| {
                st.set_sights(rows(list));
                st.set_sight_note(note.into());
            });
        });
    });
}

/// Jump the sky to a moment and look that way.
fn visit(i: usize) {
    let now = sky::now();
    let Some((pick, time, az, alt)) = model(|m| m.sights.get(i).map(|s| (s.pick.clone(), s.time, s.az, s.alt))) else { return };
    set_offset(time - now);
    scene().change(|v| {
        v.pick = Some(pick);
        v.aim = Some((az, alt.clamp(14.0, 80.0)));
    });
}

fn set_offset(seconds: f64) {
    scene().change(|v| v.offset = seconds);
    with_state(|st| st.set_slide((0.5 + seconds / SLIDE / 2.0).clamp(0.0, 1.0) as f32));
}

// ---------------------------------------------------------------- launches

fn when(l: &Launch) -> String {
    match l.time {
        None => "Date not set".into(),
        Some(t) if l.timed() => format!("{}, {}", date(t), clock(t)),
        Some(t) if l.precision == "Day" => date(t),
        Some(t) => sky::month(t),
    }
}

/// The launch the countdown is for.
fn next_launch(all: &[Launch]) -> Option<usize> {
    all.iter().position(|l| l.timed() && l.time.is_some_and(|t| t > sky::now() - 1800.0))
}

fn load_launches(asked: bool) {
    let now = sky::now();
    let go = model(|m| {
        let go = !m.launches_loading && now - m.launches_at > data::LAUNCHES_LAST && (asked || now - m.launches_failed > RETRY);
        m.launches_loading |= go;
        go
    });
    if !go {
        return;
    }
    with_state(|st| {
        if st.get_launches().row_count() == 0 {
            st.set_launch_note("Loading launches…".into());
        }
        st.set_launch_failed(false);
    });
    std::thread::spawn(move || {
        let r = data::launches();
        let list = r.as_ref().map(|r| r.0.clone()).unwrap_or_default();
        post(move || {
            model(|m| m.launches_loading = false);
            match r {
                Ok((list, at)) => {
                    model(|m| {
                        (m.launches, m.launches_at) = (list, at);
                        if sky::now() - at > data::LAUNCHES_LAST {
                            m.launches_failed = sky::now();
                        }
                    });
                    show_launches();
                }
                Err(e) => {
                    model(|m| m.launches_failed = sky::now());
                    with_state(|st| {
                        if st.get_launches().row_count() == 0 {
                            st.set_launch_note(e.into());
                            st.set_launch_failed(true);
                        }
                    });
                }
            }
        });
        // Pictures come in one by one: first the next launch's, small and then large.
        let next = next_launch(&list);
        if let Some(l) = next.map(|i| &list[i]) {
            for (url, most) in [(&l.thumb, 3_000_000), (&l.photo, 4_000_000)] {
                if let Some(p) = url.as_deref().and_then(|u| fetch::picture("space", u, 720, 480, most)) {
                    let title = l.title.clone();
                    post(move || {
                        with_state(|st| {
                            if st.get_next().title == title.as_str() {
                                st.set_photo(Image::from_rgb8(p));
                            }
                        })
                    });
                }
            }
        }
        for l in list.iter().filter(|l| l.time.is_none_or(|t| t > sky::now())) {
            let Some(p) = l.thumb.as_deref().and_then(|u| fetch::picture("space", u, 144, 104, 3_000_000)) else { continue };
            let (title, time) = (l.title.clone(), when(l));
            post(move || {
                with_state(|st| {
                    let m = st.get_launches();
                    for i in 0..m.row_count() {
                        if let Some(mut r) = m.row_data(i).filter(|r| r.title == title.as_str() && r.when == time.as_str()) {
                            r.picture = Image::from_rgb8(p.clone());
                            m.set_row_data(i, r);
                        }
                    }
                })
            });
        }
        fetch::tidy("space", 30);
    });
}

fn show_launches() {
    let all = model(|m| m.launches.clone());
    let next = next_launch(&all);
    let row = |l: &Launch| SpaceLaunch {
        title: l.title.as_str().into(),
        when: when(l).into(),
        detail: [&l.rocket, &l.provider].into_iter().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ").into(),
        site: l.site.as_str().into(),
        about: l.about.as_str().into(),
        status: l.status.as_str().into(),
        confirmed: l.status == "Confirmed",
        picture: Default::default(),
    };
    let list: Vec<SpaceLaunch> = all
        .iter()
        .enumerate()
        .filter(|(i, l)| Some(*i) != next && l.time.is_none_or(|t| t > sky::now()))
        .map(|(_, l)| row(l))
        .collect();
    with_state(|st| {
        let new = next.map(|i| row(&all[i])).unwrap_or_default();
        if new.title != st.get_next().title {
            st.set_photo(Default::default());
        }
        st.set_next(new);
        st.set_launch_note(if list.is_empty() && next.is_none() { "No launches are listed right now." } else { "" }.into());
        st.set_launches(rows(list));
    });
    count_down();
}

fn count_down() {
    let left = model(|m| next_launch(&m.launches).and_then(|i| m.launches[i].time)).map(|t| t - sky::now());
    let text = match left {
        None => String::new(),
        Some(s) if s <= 0.0 => "Launching now".into(),
        Some(s) => {
            let s = s as u64;
            let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
            if d > 0 { format!("{d}d {h}h {m:02}m") } else { format!("{h}:{m:02}:{:02}", s % 60) }
        }
    };
    with_state(|st| {
        if st.get_countdown() != text.as_str() {
            st.set_countdown(text.into());
        }
    });
}

// ---------------------------------------------------------------- wiring

/// Once a second: draw only while the page is on screen, and refresh what has grown old.
fn tick() {
    let on = SCREEN.with(|s| s.borrow().as_ref().is_none_or(|s| s.is_on()));
    let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) else { return };
    let open = on && ui.global::<AppState>().get_current() == "space";
    let tab = ui.global::<SpaceState>().get_tab();
    let active = open && tab < 2;
    if scene().read(|v| v.active != active || v.sky != (tab == 1)) {
        scene().change(|v| (v.active, v.sky) = (active, tab == 1));
    }
    if !open {
        return;
    }
    match tab {
        0 => load_orbits(false),
        1 => plan(),
        _ => {
            load_launches(false);
            count_down();
        }
    }
}

fn pointer(kind: i32, x: f64, y: f64) {
    match kind {
        0 => model(|m| m.finger = Some(((x, y), (x, y), false))),
        1 => {
            let Some((dx, dy)) = model(|m| {
                let (start, last, moved) = m.finger.as_mut()?;
                *moved |= (x - start.0).hypot(y - start.1) > 8.0;
                if !*moved {
                    return None;
                }
                let d = (x - last.0, y - last.1);
                *last = (x, y);
                Some(d)
            }) else {
                return;
            };
            scene().change(|v| {
                if v.sky {
                    // Degrees per pixel in the middle of the picture.
                    let k = v.fov / 640.0;
                    v.aim = None;
                    v.az = (v.az - dx * k / v.alt.to_radians().cos().max(0.25)).rem_euclid(360.0);
                    v.alt = (v.alt + dy * k).clamp(3.0, 89.0);
                } else {
                    let k = (v.zoom / 255.0).min(1.3 / 255.0) * 57.3;
                    v.lon = (v.lon - dx * k + 540.0).rem_euclid(360.0) - 180.0;
                    v.lat = (v.lat + dy * k).clamp(-88.0, 88.0);
                }
            });
        }
        2 => {
            if let Some((_, _, false)) = model(|m| m.finger.take()) {
                let hit = scene().at(x, y);
                if scene().read(|v| v.sky) {
                    scene().change(|v| v.pick = hit);
                } else if let Some(Pick::Sat(id)) = hit {
                    choose(Some(id));
                }
            }
        }
        _ => model(|m| m.finger = None),
    }
}

pub struct Handle {
    _tick: Timer,
}

impl Handle {
    pub fn opened(&self) {
        // The page becomes current right after this call.
        Timer::single_shot(Duration::from_millis(1), tick);
    }
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    SCREEN.with(|s| *s.borrow_mut() = Some(screen.clone()));
    let (name, place) = load_place();
    let _ = PLACE_NAME.set(name.clone());
    let _ = SCENE.set(Scene::new(place, name));

    let st = ui.global::<SpaceState>();
    st.set_place(place_name().into());
    st.set_groups(rows(GROUPS.iter().map(|g| g.name.into()).collect()));
    st.set_labels(ModelRc::from(LABELS.with(|l| l.clone())));
    st.on_select_tab(|i| {
        with_state(|st| {
            st.set_tab(i.clamp(0, 2));
            st.set_picture(Default::default());
        });
        LABELS.with(|l| l.set_vec(Vec::new()));
        // Whatever frame was on its way belongs to the other tab.
        scene().taken();
        tick();
    });
    st.on_select_group(|i| select_group(i.max(0) as usize));
    st.on_select_speed(|i| {
        let i = (i.max(0) as usize).min(RATES.len() - 1);
        scene().change(|v| v.set_rate(RATES[i]));
        with_state(|st| st.set_speed(i as i32));
    });
    st.on_pointer(|kind, x, y| pointer(kind, x as f64, y as f64));
    st.on_zoom(|closer| {
        let f = if closer { 1.0 / 1.4 } else { 1.4 };
        scene().change(|v| {
            if v.sky {
                v.fov_to = (v.fov_to * f).clamp(18.0, 130.0);
            } else {
                v.zoom_to = (v.zoom_to * f).clamp(0.45, 9.0);
            }
        });
    });
    st.on_slide_to(|v| set_offset((v as f64 - 0.5) * 2.0 * SLIDE));
    st.on_back_to_now(|| {
        set_offset(0.0);
        scene().change(|v| v.pick = None);
    });
    st.on_visit(|i| visit(i.max(0) as usize));
    st.on_retry(|| {
        with_state(|st| match st.get_tab() {
            0 => load_orbits(true),
            _ => load_launches(true),
        });
    });

    std::thread::Builder::new()
        .name("space".into())
        .spawn(|| scene().run(|f| post(move || show_frame(f))))
        .expect("space thread");
    screen.on_change(|_| Timer::single_shot(Duration::from_millis(1), tick));
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), tick);
    Handle { _tick: timer }
}
