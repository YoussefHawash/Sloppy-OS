//! News: US politics, tech, space and the world, from about 35 outlets.
//!
//! sources.rs lists the feeds, feed.rs reads them, rank.rs finds the same story in several
//! outlets and puts the most reported first, data.rs downloads. Feeds are asked again every
//! 10 minutes, only while the page is open.
//!
//! Stories open as text on the tablet where the outlet allows it. Video plays on the PC,
//! because the tablet has neither a browser nor sound.

mod data;
mod feed;
mod rank;
mod sources;

use crate::modules::deck::link;
use crate::modules::fetch::{self, now};
use crate::platform::power::ScreenPower;
use crate::platform::request_transition;
use crate::{AppState, AppWindow, NewsCard, NewsOther, NewsState};
use data::Kept;
use feed::Article;
use rank::Story;
use slint::{Color, ComponentHandle, Image, Model as _, ModelRc, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use sources::{CHANNELS, FEEDS, REGIONS, SECTIONS, Section};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

type Pixels = SharedPixelBuffer<Rgb8Pixel>;

const TOP: usize = 0;
const WORLD: usize = 4;
const LIVE: usize = 5;
/// After a failed download, wait this long before trying again without being asked.
const RETRY: f64 = 300.0;
/// New stories don't move the list while it is being used.
const QUIET: f64 = 25.0;
/// On air: seconds per story, and how long it keeps the screen on.
const AIR_STEP: f64 = 14.0;
const AIR_LASTS: f64 = 2.0 * 3600.0;
const PICTURE_MOST: u64 = 4_500_000;

/// What a card on the list stands for.
#[derive(Clone, Copy)]
enum Target {
    Nothing,
    Story(usize),
    Channel(usize),
}

/// The story being read: every outlet's version of it.
struct Reading {
    reports: Vec<(usize, Article)>,
    at: usize,
    section: Section,
    picture: Option<String>,
}

struct Slide {
    feed: usize,
    article: Article,
    section: Section,
    outlets: usize,
    reports: Vec<(usize, Article)>,
    pictures: Vec<String>,
}

#[derive(Default)]
struct Air {
    slides: Vec<Arc<Slide>>,
    at: usize,
    since: f64,
    started: f64,
    paused: bool,
    /// By slide; None when it has no picture that works.
    pictures: HashMap<usize, Option<Pixels>>,
    asked: HashSet<usize>,
}

#[derive(Default)]
struct Model {
    kept: Arc<Kept>,
    stories: Arc<Vec<Story>>,
    /// Downloaded, but the list is in use.
    waiting: Option<(Arc<Kept>, Arc<Vec<Story>>)>,
    started: bool,
    loading: bool,
    failed: f64,
    touched: f64,
    built: f64,
    region: usize,
    targets: Vec<Target>,
    /// Pictures on the open tab, by story address.
    pictures: HashMap<String, Pixels>,
    no_picture: HashSet<String>,
    read: HashSet<String>,
    reading: Option<Reading>,
    /// Article pages already fetched.
    texts: HashMap<String, Result<(Vec<String>, Option<String>), String>>,
    /// Per channel: the title when live, None when not.
    live: HashMap<usize, Result<Option<String>, String>>,
    live_at: f64,
    live_loading: bool,
    air: Option<Air>,
    message_until: f64,
}

thread_local! {
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static SCREEN: RefCell<Option<Rc<ScreenPower>>> = const { RefCell::new(None) };
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
    static CARDS: Rc<VecModel<NewsCard>> = Rc::new(VecModel::default());
}
/// Bumped when another list or story is shown, so that picture downloads for the old one stop.
static LIST: AtomicU64 = AtomicU64::new(0);
static STORY: AtomicU64 = AtomicU64::new(0);

fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}
fn with_state(f: impl FnOnce(&NewsState)) {
    if let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) {
        f(&ui.global::<NewsState>());
    }
}
fn tab() -> usize {
    let mut t = 0;
    with_state(|st| t = st.get_tab().max(0) as usize);
    t
}
fn post(f: impl FnOnce() + Send + 'static) {
    let _ = slint::invoke_from_event_loop(f);
}
fn rows<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
fn tone(s: Section) -> Color {
    Color::from_argb_encoded(0xff00_0000 | s.color())
}

fn ago(t: f64) -> String {
    let m = ((now() - t) / 60.0).max(0.0) as u64;
    match m {
        0..=1 => "just now".into(),
        2..=59 => format!("{m} min ago"),
        60..=1439 => format!("{} h ago", m / 60),
        1440..=2879 => "yesterday".into(),
        _ => format!("{} days ago", m / 1440),
    }
}

fn say(text: &str, bad: bool) {
    model(|m| m.message_until = now() + if bad { 8.0 } else { 4.0 });
    with_state(|st| {
        st.set_message(text.into());
        st.set_message_bad(bad);
    });
}

// ---------------------------------------------------------------- downloading

fn refresh(asked: bool) {
    let t = now();
    let Some(old) = model(|m| {
        let go = !m.loading && (asked || (t - m.kept.at > data::FEEDS_LAST && t - m.failed > RETRY && m.waiting.is_none()));
        m.loading |= go;
        go.then(|| m.kept.clone())
    }) else {
        return;
    };
    let first = model(|m| m.stories.is_empty());
    status();
    std::thread::spawn(move || {
        let r = data::refresh(&old, now(), move |n| {
            if n % 3 == 0 {
                post(move || with_state(|st| {
                    let text = format!("Loading {n} of {} feeds…", FEEDS.len());
                    if first {
                        st.set_note(text.as_str().into());
                    }
                    st.set_status(text.into());
                }));
            }
        });
        let r = r.map(|k| {
            let stories = rank::stories(&k.lists(), now());
            (Arc::new(k), Arc::new(stories))
        });
        post(move || {
            model(|m| m.loading = false);
            match r {
                Ok(new) => {
                    model(|m| (m.failed, m.waiting) = (0.0, Some(new)));
                    take_waiting();
                }
                Err(e) => {
                    model(|m| m.failed = now());
                    eprintln!("news: {e}");
                    with_state(|st| {
                        if model(|m| m.stories.is_empty()) {
                            st.set_note(e.as_str().into());
                        }
                    });
                }
            }
            status();
        });
        fetch::tidy("news", 3);
    });
}

/// Show what was downloaded, unless somebody is reading the list right now.
fn take_waiting() {
    let took = model(|m| {
        let busy = m.reading.is_some() || (now() - m.touched < QUIET && !m.stories.is_empty());
        if busy && m.air.is_none() {
            return false;
        }
        let Some((kept, stories)) = m.waiting.take() else { return false };
        (m.kept, m.stories) = (kept, stories);
        true
    });
    if took {
        with_state(|st| st.set_note(Default::default()));
        build();
        if model(|m| m.air.is_some()) {
            fill_air();
        }
        status();
    }
}

fn status() {
    let (loading, failed, at, tab) = (model(|m| m.loading), model(|m| m.failed > 0.0), model(|m| m.kept.at), tab());
    with_state(|st| {
        st.set_failed(failed && !loading);
        st.set_status(
            match () {
                _ if tab == LIVE => "Tap a channel to watch it on the PC".into(),
                _ if loading => "Loading…".into(),
                _ if failed => "No connection. Tap to try again".into(),
                _ if at == 0.0 => String::new(),
                _ => format!("Updated {}", ago(at)),
            }
            .into(),
        )
    });
}

// ---------------------------------------------------------------- the list

/// Puts cards one under the other.
struct Sheet {
    cards: Vec<NewsCard>,
    targets: Vec<Target>,
    /// Picture sizes in logical pixels, by card.
    pictures: Vec<(usize, u32, u32)>,
    end: f32,
}

impl Sheet {
    fn put(&mut self, target: Target, kind: i32, (x, y, w, h): (f32, f32, f32, f32), c: NewsCard) {
        match kind {
            1 => self.pictures.push((self.cards.len(), w as u32, w as u32 / 2)),
            3 => self.pictures.push((self.cards.len(), 150, 100)),
            4 => self.pictures.push((self.cards.len(), 440, 248)),
            _ => {}
        }
        self.end = self.end.max(y + h);
        self.cards.push(NewsCard { kind, x, y, w, h, ..c });
        self.targets.push(target);
    }
    fn heading(&mut self, at: (f32, f32, f32), s: Section, note: &str) {
        self.put(Target::Nothing, 0, (at.0, at.1, at.2, 18.0), NewsCard { title: s.name().into(), meta: note.into(), tone: tone(s), ..Default::default() });
    }
    fn story(&mut self, all: &[Story], i: usize, kind: i32, at: (f32, f32, f32, f32), read: &HashSet<String>) {
        let s = &all[i];
        let a = &s.lead().article;
        self.put(Target::Story(i), kind, at, NewsCard {
            title: a.title.as_str().into(),
            text: a.summary.as_str().into(),
            meta: meta(s.lead().feed, a.time, s.outlets).into(),
            tag: FEEDS[s.lead().feed].outlet.trim_start_matches("The ").chars().take(1).collect::<String>().into(),
            tone: tone(s.section),
            read: read.contains(&a.url),
            ..Default::default()
        });
    }
}

fn meta(feed: usize, time: f64, outlets: usize) -> String {
    let more = if outlets > 1 { format!(" · {outlets} outlets") } else { String::new() };
    format!("{} · {}{more}", FEEDS[feed].outlet, ago(time))
}

fn pick_section(all: &[Story], s: Section, most: usize, but: &[usize]) -> Vec<usize> {
    let t = now();
    rank::varied(all.iter().enumerate().filter(|(i, x)| x.in_section(s) && !but.contains(i)).map(|(i, x)| (i, x.score_in(s, t))).collect(), all, most)
}

/// Lays out the open tab.
fn build() {
    let tab = tab();
    let mut sheet = Sheet { cards: vec![], targets: vec![], pictures: vec![], end: 0.0 };
    let all = model(|m| {
        m.built = now();
        m.stories.clone()
    });
    let empty = model(|m| {
        let read = &m.read;
        if tab == LIVE {
            for (i, c) in CHANNELS.iter().enumerate() {
                let at = (16.0 + (i % 4) as f32 * 235.0, 2.0 + (i / 4) as f32 * 126.0, 223.0, 114.0);
                let (on, text) = match m.live.get(&i) {
                    None => (false, String::new()),
                    Some(Ok(Some(t))) => (true, t.clone()),
                    Some(Ok(None)) => (false, "Not live now. Opens the channel".into()),
                    Some(Err(_)) => (false, "Couldn't check".into()),
                };
                sheet.put(Target::Channel(i), 5, at, NewsCard { title: c.name.into(), meta: c.about.into(), text: text.into(), on, ..Default::default() });
            }
            return false;
        }
        if all.is_empty() {
            return true;
        }
        if tab == TOP {
            let t = now();
            let mut used = rank::varied(all.iter().enumerate().map(|(i, s)| (i, s.score(t))).collect(), &all, 1);
            sheet.story(&all, used[0], 1, (16.0, 2.0, 464.0, 330.0), read);
            let world = pick_section(&all, Section::World, 4, &used);
            sheet.heading((496.0, 2.0, 448.0), Section::World, "");
            for (n, i) in world.iter().enumerate() {
                sheet.story(&all, *i, 2, (496.0, 24.0 + n as f32 * 77.0, 448.0, 76.0), read);
            }
            used.extend(world);
            for (n, s) in [Section::Politics, Section::Tech, Section::Space].into_iter().enumerate() {
                let x = 16.0 + n as f32 * 315.0;
                sheet.heading((x, 350.0, 298.0), s, "");
                for (k, i) in pick_section(&all, s, 5, &used).into_iter().enumerate() {
                    if k == 0 {
                        sheet.story(&all, i, 1, (x, 378.0, 298.0, 230.0), read);
                    } else {
                        sheet.story(&all, i, 2, (x, 614.0 + (k - 1) as f32 * 77.0, 298.0, 76.0), read);
                    }
                    used.push(i);
                }
            }
        } else {
            let s = SECTIONS[tab - 1];
            let list = if tab == WORLD && m.region > 0 {
                let t = now();
                let mine = all.iter().enumerate().filter(|(_, x)| x.in_region(m.region - 1));
                rank::varied(mine.map(|(i, x)| (i, x.score_near(m.region - 1, t))).collect(), &all, 31)
            } else {
                pick_section(&all, s, 31, &[])
            };
            for (n, i) in list.into_iter().enumerate() {
                if n == 0 {
                    sheet.story(&all, i, 4, (16.0, 2.0, 928.0, 248.0), read);
                } else {
                    let k = n - 1;
                    sheet.story(&all, i, 3, (16.0 + (k % 2) as f32 * 470.0, 264.0 + (k / 2) as f32 * 112.0, 458.0, 100.0), read);
                }
            }
        }
        false
    });

    // Pictures that are already here, and a list of those that aren't.
    let mut jobs = Vec::new();
    model(|m| {
        for &(card, w, h) in &sheet.pictures {
            let Target::Story(i) = sheet.targets[card] else { continue };
            let url = &all[i].lead().article.url;
            if let Some(p) = m.pictures.get(&format!("{url} {w}")) {
                sheet.cards[card].picture = Image::from_rgb8(p.clone());
            } else if !m.no_picture.contains(url) {
                // Without any picture, the one on the article page itself will do.
                let urls = pictures_of(&all[i]);
                let page = urls.is_empty() && FEEDS[all[i].lead().feed].readable;
                jobs.push(Job { url: url.clone(), urls, page, w, h });
            }
        }
        m.targets = sheet.targets;
    });
    CARDS.with(|c| c.set_vec(sheet.cards));
    with_state(|st| {
        st.set_content_h(sheet.end + 16.0);
        if !empty {
            st.set_note(Default::default());
        }
    });
    load_pictures(jobs);
}

/// Addresses to try for a story's picture, best first.
fn pictures_of(s: &Story) -> Vec<String> {
    s.reports.iter().filter_map(|r| r.article.image.clone()).take(3).collect()
}

/// The first that works. Without any, the picture on the article page itself.
fn find_picture(urls: &[String], page: Option<&str>, w: u32, h: u32) -> Option<Pixels> {
    let get = |u: &String| {
        let small = data::sized(u, w);
        fetch::picture("news", &small, w, h, PICTURE_MOST).or_else(|| (small != *u).then(|| fetch::picture("news", u, w, h, PICTURE_MOST))?)
    };
    urls.iter().find_map(get).or_else(|| get(&data::picture_of(page?)?))
}

struct Job {
    /// The story.
    url: String,
    urls: Vec<String>,
    page: bool,
    w: u32,
    h: u32,
}

fn load_pictures(jobs: Vec<Job>) {
    let list = LIST.fetch_add(1, Ordering::SeqCst) + 1;
    if jobs.is_empty() {
        return;
    }
    let scale = crate::SCALE as u32;
    std::thread::spawn(move || {
        data::spread(jobs.len(), 3, |j| {
            if LIST.load(Ordering::SeqCst) != list {
                return;
            }
            let Job { url, urls, page, w, h } = &jobs[j];
            let p = find_picture(urls, page.then_some(url.as_str()), w * scale, h * scale);
            let (url, w) = (url.clone(), *w);
            post(move || {
                if LIST.load(Ordering::SeqCst) != list {
                    return;
                }
                let Some(p) = p else {
                    model(|m| m.no_picture.insert(url));
                    return;
                };
                let card = model(|m| {
                    m.pictures.insert(format!("{url} {w}"), p.clone());
                    m.targets.iter().position(|t| matches!(t, Target::Story(i) if m.stories[*i].lead().article.url == url))
                });
                CARDS.with(|c| {
                    if let Some((i, mut row)) = card.and_then(|i| Some((i, c.row_data(i)?))) {
                        row.picture = Image::from_rgb8(p);
                        c.set_row_data(i, row);
                    }
                });
            });
        });
    });
}

fn select(tab: usize, region: usize) {
    model(|m| {
        m.region = region;
        m.pictures.clear();
        m.touched = 0.0;
        if m.stories.is_empty() {
            m.no_picture.clear();
        }
    });
    with_state(|st| {
        st.set_tab(tab as i32);
        st.set_region(region as i32);
        st.set_offset(0.0);
    });
    if model(|m| m.waiting.is_some()) {
        take_waiting();
    } else {
        build();
    }
    if model(|m| m.stories.is_empty()) {
        with_state(|st| st.set_note(if tab == LIVE { "" } else { "Loading the news…" }.into()));
    }
    status();
    tick();
}

fn pick(card: usize) {
    match model(|m| m.targets.get(card).copied()) {
        Some(Target::Story(i)) => {
            let all = model(|m| m.stories.clone());
            let s = &all[i];
            read(s.reports.iter().map(|r| (r.feed, r.article.clone())).collect(), 0, s.section, pictures_of(s).into_iter().next());
            model(|m| m.read.insert(s.lead().article.url.clone()));
            CARDS.with(|c| {
                if let Some(mut row) = c.row_data(card) {
                    row.read = true;
                    c.set_row_data(card, row);
                }
            });
        }
        Some(Target::Channel(i)) => {
            let live = model(|m| matches!(m.live.get(&i), Some(Ok(Some(_)))));
            let c = &CHANNELS[i];
            on_pc(c.name.into(), format!("https://www.youtube.com/@{}{}", c.handle, if live { "/live" } else { "" }));
        }
        _ => {}
    }
}

fn on_pc(what: String, url: String) {
    let name = match link::config() {
        Ok(pc) => pc.name,
        Err(e) => return say(&e, true),
    };
    say(&format!("Opening {what} on {name}…"), false);
    std::thread::spawn(move || {
        let r = link::request(serde_json::json!({ "op": "url", "url": url }), Duration::from_secs(20));
        post(move || match r {
            Ok(_) => say(&format!("{what} is open on {name}"), false),
            Err(e) => say(&e, true),
        });
        // The Deck keeps the connection for itself while its page is open.
        std::thread::sleep(Duration::from_secs(30));
        post(|| {
            if UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())).is_some_and(|ui| ui.global::<AppState>().get_current() == "news") {
                link::close_idle();
            }
        });
    });
}

// ---------------------------------------------------------------- reading a story

fn read(reports: Vec<(usize, Article)>, at: usize, section: Section, picture: Option<String>) {
    request_transition();
    model(|m| m.reading = Some(Reading { reports, at, section, picture }));
    show_story();
}

fn show_story() {
    let story = STORY.fetch_add(1, Ordering::SeqCst) + 1;
    let Some((feed, a, outlets, others, section, picture, text)) = model(|m| {
        let r = m.reading.as_ref()?;
        let (feed, a) = r.reports.get(r.at)?.clone();
        let others: Vec<NewsOther> = r
            .reports
            .iter()
            .enumerate()
            .map(|(i, (f, a))| NewsOther { outlet: FEEDS[*f].outlet.into(), title: a.title.as_str().into(), time: ago(a.time).into(), on: i == r.at })
            .collect();
        let text = m.texts.get(&a.url).cloned();
        Some((feed, a, r.reports.len(), others, r.section, r.picture.clone(), text))
    }) else {
        return;
    };
    let f = &FEEDS[feed];
    let picture = a.image.clone().or(picture);
    let known = text.is_some();
    with_state(|st| {
        st.set_picture(Default::default());
        st.set_tag(section.name().into());
        st.set_tone(tone(section));
        st.set_title(a.title.as_str().into());
        st.set_meta(meta(feed, a.time, outlets).into());
        st.set_others(rows(others));
        st.set_has_pc(link::config().is_ok());
        st.set_reading(true);
    });
    let summary = a.summary.clone();
    show_text(&summary, if f.readable { text } else { Some(Err(format!("{} doesn't let the tablet read its pages.", f.outlet))) });
    let fetch_text = f.readable && !known;
    std::thread::spawn(move || {
        let scale = crate::SCALE as u32;
        let still = move || STORY.load(Ordering::SeqCst) == story;
        let show = move |p: Option<Pixels>| {
            if let Some(p) = p {
                post(move || {
                    if still() {
                        with_state(|st| st.set_picture(Image::from_rgb8(p)));
                    }
                });
            }
        };
        std::thread::scope(|s| {
            let had = picture.is_some();
            s.spawn(move || show(find_picture(picture.as_slice(), None, 604 * scale, 302 * scale)));
            if !fetch_text {
                return;
            }
            let r = data::article(&a.url);
            let page_picture = r.as_ref().ok().and_then(|r| r.1.clone()).filter(|_| !had);
            let url = a.url.clone();
            post(move || {
                // "No connection" is worth another try, so it isn't kept.
                if r.is_ok() || r.as_ref().is_err_and(|e| !e.starts_with("No answer")) {
                    model(|m| {
                        if m.texts.len() > 40 {
                            m.texts.clear();
                        }
                        m.texts.insert(url, r.clone());
                    });
                }
                if still() {
                    show_text(&summary, Some(r));
                }
            });
            if page_picture.is_some() {
                show(find_picture(page_picture.as_slice(), None, 604 * scale, 302 * scale));
            }
        });
    });
}

/// None: still loading.
fn show_text(summary: &str, text: Option<Result<(Vec<String>, Option<String>), String>>) {
    let pc = link::config().is_ok();
    let (list, note) = match text {
        // Some outlets give away only the beginning.
        Some(Ok((p, _))) if pc && p.iter().map(String::len).sum::<usize>() < 1000 => (p, "The outlet's own page may have more: open it on the PC.".into()),
        Some(Ok((p, _))) => (p, String::new()),
        other => {
            let note = match other {
                None => "Loading the full story…".into(),
                Some(Err(e)) if pc => format!("{e} Open it on the PC to read the rest."),
                Some(Err(e)) => e,
                _ => String::new(),
            };
            ([summary].into_iter().filter(|s| !s.is_empty()).map(String::from).collect(), note)
        }
    };
    with_state(|st| {
        st.set_paragraphs(rows(list.into_iter().map(Into::into).collect()));
        st.set_story_note(note.into());
    });
}

fn close_story() {
    request_transition();
    STORY.fetch_add(1, Ordering::SeqCst);
    model(|m| {
        m.reading = None;
        m.touched = now();
    });
    with_state(|st| {
        st.set_reading(false);
        st.set_picture(Default::default());
        st.set_paragraphs(Default::default());
    });
}

// ---------------------------------------------------------------- live TV

fn check_channels() {
    let go = model(|m| {
        let go = !m.live_loading && now() - m.live_at > data::LIVE_LASTS;
        m.live_loading |= go;
        go
    });
    if !go {
        return;
    }
    std::thread::spawn(|| {
        data::spread(CHANNELS.len(), 3, |i| {
            let r = data::live(i);
            post(move || {
                model(|m| m.live.insert(i, r));
                if tab() == LIVE {
                    build();
                }
            });
        });
        post(|| {
            model(|m| {
                m.live_loading = false;
                // Nothing worked: try again soon.
                let bad = m.live.values().all(|r| r.is_err());
                m.live_at = if bad { now() - data::LIVE_LASTS + 60.0 } else { now() };
            })
        });
    });
}

// ---------------------------------------------------------------- on air

/// The subjects take turns, politics first.
fn fill_air() {
    let all = model(|m| m.stories.clone());
    let lists = SECTIONS.map(|s| pick_section(&all, s, 12, &[]));
    let mut used = HashSet::new();
    let mut slides = Vec::new();
    for n in 0..12 {
        for l in &lists {
            // Whatever the turn's subject, a story shows up once.
            let Some(&i) = l.iter().find(|i| !used.contains(*i)).filter(|_| n < l.len()) else { continue };
            used.insert(i);
            let s = &all[i];
            let r = s.lead();
            slides.push(Arc::new(Slide {
                feed: r.feed,
                article: r.article.clone(),
                section: s.section,
                outlets: s.outlets,
                reports: s.reports.iter().map(|r| (r.feed, r.article.clone())).collect(),
                pictures: pictures_of(s),
            }));
        }
    }
    model(|m| {
        if let Some(a) = &mut m.air {
            // Carry on after the story on screen.
            let current = a.slides.get(a.at).cloned();
            if let Some(c) = current {
                slides.retain(|s| s.article.url != c.article.url);
                slides.insert(0, c);
                let picture = a.pictures.remove(&a.at);
                a.pictures.clear();
                a.asked.clear();
                if let Some(p) = picture {
                    a.pictures.insert(0, p);
                    a.asked.insert(0);
                }
            }
            (a.slides, a.at) = (slides, 0);
        }
    });
}

fn start_air() {
    if model(|m| m.stories.is_empty()) {
        return say("The news is still loading.", false);
    }
    let t = now();
    model(|m| m.air = Some(Air { since: t, started: t, ..Default::default() }));
    fill_air();
    request_transition();
    with_state(|st| {
        st.set_air_paused(false);
        st.set_on_air(true);
    });
    go_to(0);
}

fn stop_air() {
    if model(|m| m.air.take()).is_some() {
        request_transition();
        with_state(|st| {
            st.set_on_air(false);
            st.set_picture(Default::default());
        });
    }
}

fn go_to(step: i32) {
    let Some((slide, picture, next, at, n)) = model(|m| {
        let a = m.air.as_mut()?;
        let n = a.slides.len();
        if n == 0 {
            return None;
        }
        a.at = (a.at as i32 + step).rem_euclid(n as i32) as usize;
        a.since = now();
        // A picture is 6 MB: keep the ones around this story.
        let near = |i: usize| [0, 1, n - 1].iter().any(|d| (a.at + d) % n == i);
        a.pictures.retain(|i, _| near(*i));
        a.asked.retain(|i| near(*i));
        Some((a.slides[a.at].clone(), a.pictures.get(&a.at).cloned().flatten(), a.slides[(a.at + 1) % n].article.title.clone(), a.at, n))
    }) else {
        return;
    };
    request_transition();
    with_state(|st| {
        st.set_picture(picture.map(Image::from_rgb8).unwrap_or_default());
        st.set_tag(slide.section.name().into());
        st.set_tone(tone(slide.section));
        st.set_title(slide.article.title.as_str().into());
        st.set_air_text(slide.article.summary.as_str().into());
        st.set_meta(meta(slide.feed, slide.article.time, slide.outlets).into());
        st.set_air_next(next.into());
        st.set_air_count(format!("{} / {n}", at + 1).into());
        st.set_air_progress(0.0);
    });
    load_slide(at);
    load_slide((at + 1) % n);
}

fn load_slide(i: usize) {
    let Some(slide) = model(|m| {
        let a = m.air.as_mut()?;
        a.asked.insert(i).then(|| a.slides[i].clone())
    }) else {
        return;
    };
    std::thread::spawn(move || {
        let page = (slide.pictures.is_empty() && FEEDS[slide.feed].readable).then_some(slide.article.url.as_str());
        // Outlets' pictures are about this wide; the shading hides the enlargement.
        let p = find_picture(&slide.pictures, page, 960, 570).and_then(|p| shade(&p));
        post(move || {
            let shown = model(|m| {
                let a = m.air.as_mut()?;
                // The list may have been refilled meanwhile.
                if !a.slides.get(i).is_some_and(|s| s.article.url == slide.article.url) {
                    return None;
                }
                a.pictures.insert(i, p.clone());
                (a.at == i).then_some(())
            });
            if let (Some(()), Some(p)) = (shown, p) {
                request_transition();
                with_state(|st| st.set_picture(Image::from_rgb8(p)));
            }
        });
    });
}

/// Enlarged to the page, and darker towards the bottom, where the text is.
fn shade(p: &Pixels) -> Option<Pixels> {
    let (w, h) = ((960.0 * crate::SCALE) as u32, (570.0 * crate::SCALE) as u32);
    let img = image::RgbImage::from_raw(p.width(), p.height(), p.as_bytes().to_vec())?;
    let mut img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    let row = w as usize * 3;
    for (y, line) in img.chunks_exact_mut(row).enumerate() {
        let y = y as f32 / h as f32;
        // The strip at the top holds white text too.
        let light = (0.72 + 0.5 * (y / 0.25).min(0.4)).min(0.9) - 0.82 * ((y - 0.2) / 0.5).clamp(0.0, 1.0);
        let k = (light * 256.0) as u32;
        for (b, dark) in line.iter_mut().zip([7u32, 9, 12].into_iter().cycle()) {
            *b = ((*b as u32 * k + dark * (256 - k)) >> 8) as u8;
        }
    }
    Some(SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h))
}

fn air_tick(screen: Option<&ScreenPower>) {
    let t = now();
    let Some((ended, since, paused, ready)) = model(|m| {
        let a = m.air.as_ref()?;
        let next = (a.at + 1) % a.slides.len().max(1);
        Some((t - a.started > AIR_LASTS, t - a.since, a.paused, a.pictures.contains_key(&next)))
    }) else {
        return;
    };
    if ended {
        return stop_air();
    }
    if let Some(s) = screen {
        s.poke();
    }
    if paused {
        return;
    }
    with_state(|st| st.set_air_progress((since / AIR_STEP).min(1.0) as f32));
    // A slow picture may take a little longer, but doesn't stop the show.
    if since >= AIR_STEP && (ready || since > AIR_STEP * 2.0) {
        go_to(1);
    }
}

// ---------------------------------------------------------------- wiring

/// Once a second, and only while the page is on screen.
fn tick() {
    let screen = SCREEN.with(|s| s.borrow().clone());
    let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) else { return };
    if ui.global::<AppState>().get_current() != "news" {
        return stop_air();
    }
    if screen.as_ref().is_some_and(|s| !s.is_on()) {
        return;
    }
    let t = now();
    if model(|m| !std::mem::replace(&mut m.started, true)) {
        with_state(|st| st.set_note("Loading the news…".into()));
        // The last news first, while the new is on its way.
        std::thread::spawn(|| {
            let kept = Kept::load();
            let stories = rank::stories(&kept.lists(), now());
            post(move || {
                model(|m| (m.kept, m.stories) = (Arc::new(kept), Arc::new(stories)));
                build();
                refresh(false);
                status();
            });
        });
        return;
    }
    if model(|m| m.kept.at > 0.0 || m.failed > 0.0) {
        refresh(false);
    }
    take_waiting();
    if tab() == LIVE {
        check_channels();
    } else if model(|m| t - m.built > 60.0 && t - m.touched > QUIET && m.reading.is_none() && m.air.is_none() && !m.stories.is_empty()) {
        build(); // "5 min ago" has moved on
        status();
    }
    if model(|m| m.message_until > 0.0 && t > m.message_until) {
        dismiss();
    }
    air_tick(screen.as_deref());
}

fn dismiss() {
    model(|m| m.message_until = 0.0);
    with_state(|st| st.set_message(Default::default()));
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

    let st = ui.global::<NewsState>();
    st.set_tabs(rows(["Top"].into_iter().chain(SECTIONS.map(Section::name)).chain(["Live TV"]).map(Into::into).collect()));
    st.set_regions(rows(["Everywhere"].into_iter().chain(REGIONS).map(Into::into).collect()));
    st.set_cards(ModelRc::from(CARDS.with(|c| c.clone())));
    st.on_select_tab(|i| select((i.max(0) as usize).min(LIVE), 0));
    st.on_select_region(|i| select(WORLD, (i.max(0) as usize).min(REGIONS.len())));
    st.on_hit(|x, y| {
        CARDS.with(|c| c.iter().position(|c| c.kind != 0 && x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h)).map_or(-1, |i| i as i32)
    });
    st.on_pick(|i| pick(i.max(0) as usize));
    st.on_touched(|| model(|m| m.touched = now()));
    st.on_retry(|| refresh(true));
    st.on_dismiss(dismiss);
    st.on_close_story(close_story);
    st.on_pick_other(|i| {
        let changed = model(|m| m.reading.as_mut().is_some_and(|r| {
            let ok = i >= 0 && (i as usize) < r.reports.len() && r.at != i as usize;
            if ok {
                r.at = i as usize;
            }
            ok
        }));
        if changed {
            request_transition();
            show_story();
        }
    });
    st.on_open_on_pc(|| {
        if let Some((f, a)) = model(|m| m.reading.as_ref().and_then(|r| r.reports.get(r.at).cloned())) {
            on_pc(format!("The {} story", FEEDS[f].outlet.trim_start_matches("The ")), a.url);
        }
    });
    st.on_start_air(start_air);
    st.on_stop_air(stop_air);
    st.on_step_air(go_to);
    st.on_pause_air(|| {
        let Some(paused) = model(|m| m.air.as_mut().map(|a| {
            a.paused = !a.paused;
            a.since = now();
            a.paused
        })) else {
            return;
        };
        with_state(|st| {
            st.set_air_paused(paused);
            st.set_air_progress(0.0);
        });
    });
    st.on_read_air(|| {
        let slide = model(|m| m.air.as_ref().and_then(|a| a.slides.get(a.at).cloned()));
        if let Some(s) = slide {
            stop_air();
            model(|m| m.read.insert(s.article.url.clone()));
            read(s.reports.clone(), 0, s.section, s.pictures.first().cloned());
        }
    });

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), tick);
    screen.on_change(|_| Timer::single_shot(Duration::from_millis(1), tick));
    Handle { _tick: timer }
}
