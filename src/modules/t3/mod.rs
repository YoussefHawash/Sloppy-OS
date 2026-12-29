//! T3 Code module: a remote for T3 Code agents running on your computers.
//!
//! The tablet can't run T3's web UI (no browser, no GPU), so this is a native page:
//! environments (computers running T3 Code), their projects and threads, a thread's
//! conversation, a composer, model switching, usage, and forms to add environments
//! and projects.
//!
//! Environments are paired with T3's one-time links. The tablet reads snapshots
//! while the page is visible and uses WebSocket RPC for commands.

mod api;
mod chat;
mod code;
mod input;
mod text;

use api::Env;
use crate::platform::power::ScreenPower;
use crate::{AppState, AppWindow, T3Choice, T3Env, T3Msg, T3Project, T3State, T3Thread, T3UsageAccount, T3UsageWindow};
use serde_json::{Value, json};
use slint::{ComponentHandle, Image, Model as _, ModelRc, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TICK: Duration = Duration::from_secs(1);
const PROJECTS_EVERY: Duration = Duration::from_secs(30);
const POLL_RUNNING: Duration = Duration::from_secs(3);
const POLL_IDLE: Duration = Duration::from_secs(8);
const MESSAGES: usize = 30;
const MAX_TEXT: usize = 2400;

/// Pre-rendered message widths (physical px): the conversation column is 593
/// logical px wide (see T3Page); user bubbles are at most 78 % of it minus padding.
const ASSISTANT_W: usize = 1178;
const USER_W: usize = 860;
/// Keep in sync with Theme.bg / T3Colors.bubble.
const BG: [u8; 3] = [0x07, 0x09, 0x0c];
const BUBBLE: [u8; 3] = [0x18, 0x20, 0x29];

// ---------------------------------------------------------------- config

#[derive(Clone, Default)]
struct Config {
    envs: Vec<Env>,
    current: usize,
}

fn config_path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config/assistant/t3.json"))
}

fn load_config() -> Config {
    let v: Value = config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    let envs: Vec<Env> = v["environments"].as_array().into_iter().flatten()
        .filter_map(|entry| serde_json::from_value(entry.clone()).ok())
        .collect();
    let current = v["current"].as_str().and_then(|name| envs.iter().position(|e| e.name == name)).unwrap_or(0);
    Config { envs, current }
}

fn save_config(cfg: &Config) -> std::io::Result<()> {
    let path = config_path().ok_or_else(|| std::io::Error::other("Home directory is unavailable"))?;
    let parent = path.parent().unwrap();
    std::fs::create_dir_all(parent)?;
    let doc = json!({ "environments": cfg.envs, "current": cfg.envs.get(cfg.current).map(|e| &e.name) });
    let tmp = parent.join(format!(".t3-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let result = (|| {
        file.write_all(&serde_json::to_vec_pretty(&doc)?)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

// ---------------------------------------------------------------- formatting

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// "2026-11-29T02:35:34.807Z" -> unix seconds (UTC).
fn parse_time(s: &str) -> Option<i64> {
    if s.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + se)
}

fn ago(s: &str) -> String {
    let Some(t) = parse_time(s) else { return String::new() };
    let d = (now_secs() - t).max(0);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        _ => format!("{} d ago", d / 86400),
    }
}

/// "claude-opus-5-5" -> "Claude Opus 5.5", "gpt-6.2-sol" -> "GPT-6.2 Sol".
fn model_name(slug: &str) -> String {
    if slug.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = slug.split('-').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let p = parts[i];
        if p.chars().all(|c| c.is_ascii_digit() || c == '.') {
            let mut num = p.to_string();
            while i + 1 < parts.len() && parts[i + 1].chars().all(|c| c.is_ascii_digit()) {
                i += 1;
                num.push('.');
                num.push_str(parts[i]);
            }
            match out.last_mut() {
                Some(last) if last == "GPT" => last.push_str(&format!("-{num}")),
                _ => out.push(num),
            }
        } else if p.eq_ignore_ascii_case("gpt") {
            out.push("GPT".into());
        } else {
            let mut c = p.chars();
            out.push(c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default());
        }
        i += 1;
    }
    out.join(" ")
}

fn status_text(status: &str, pending: i64) -> (String, String) {
    let s = if pending > 0 { "waiting" } else { status };
    let text = match s {
        "running" => "Running",
        "waiting" => "Needs input",
        "completed" => "Done",
        "failed" => "Failed",
        "interrupted" => "Stopped",
        "" => "",
        other => other,
    };
    let id = match s {
        "running" | "waiting" | "completed" | "failed" | "interrupted" => s,
        _ => "idle",
    };
    (id.to_owned(), text.to_owned())
}

/// Light Markdown cleanup for plain-text display.
fn plain(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut in_fence = false;
    for line in md.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let mut l = if in_fence {
            format!("  {line}")
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            format!("{}• {rest}", &line[..line.len() - t.len()])
        } else {
            let h = t.trim_start_matches('#');
            if h.len() < t.len() && h.starts_with(' ') { h.trim_start().to_owned() } else { line.to_owned() }
        };
        if !in_fence {
            l = l.replace("**", "").replace("__", "").replace('`', "");
            l = strip_links(&l);
        }
        out.push_str(&l);
        out.push('\n');
    }
    let mut s = out.trim_end().to_owned();
    if s.chars().count() > MAX_TEXT {
        s = s.chars().take(MAX_TEXT).collect::<String>() + " …";
    }
    s
}

fn strip_links(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|i| open + i) else { break };
        let Some(end) = rest[close..].find(')').map(|i| close + i) else { break };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- pre-rendered messages

type Buf = SharedPixelBuffer<Rgb8Pixel>;

fn render_cache() -> &'static Mutex<HashMap<(bool, String), Option<Buf>>> {
    static C: OnceLock<Mutex<HashMap<(bool, String), Option<Buf>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn render_message(user: bool, text: &str) -> Option<Buf> {
    let key = (user, text.to_owned());
    if let Some(b) = render_cache().lock().unwrap().get(&key) {
        return b.clone();
    }
    let style = if user {
        text::Style::text([0xf2, 0xf2, 0xf5], BUBBLE, USER_W)
    } else {
        text::Style::text([0xdc, 0xdc, 0xe3], BG, ASSISTANT_W)
    };
    let b = text::render(text, &style);
    let mut c = render_cache().lock().unwrap();
    if c.len() > 400 {
        c.clear();
    }
    c.insert(key, b.clone());
    b
}

fn msg(user: bool, text: String, pending: bool, buf: Option<Buf>) -> T3Msg {
    match buf {
        Some(b) => {
            let (w, h) = (b.width() as f32 / crate::SCALE, b.height() as f32 / crate::SCALE);
            T3Msg { user, text: text.into(), pending, has_img: true, img: Image::from_rgb8(b), w, h, ..Default::default() }
        }
        None => T3Msg { user, text: text.into(), pending, ..Default::default() },
    }
}

// ---------------------------------------------------------------- state

struct Provider {
    id: String,
    name: String,
    driver: String,
    models: Vec<ProviderModel>,
}

struct ProviderModel {
    id: String,
    name: String,
    reasoning: Option<Reasoning>,
}

struct Reasoning {
    id: String,
    options: Vec<(String, String)>,
}

fn reasoning(model: &Value) -> Option<Reasoning> {
    let descriptor = model["options"].as_array()?.iter().find(|option| {
        option["type"] == "select"
            && (option["role"] == "reasoning" || matches!(option["id"].as_str(), Some("effort" | "reasoningEffort" | "thinkingEffort")))
    })?;
    let options: Vec<_> = descriptor["options"].as_array()?.iter().filter_map(|option| {
        let id = option["id"].as_str()?;
        Some((id.into(), option["label"].as_str().unwrap_or(id).into()))
    }).collect();
    if options.is_empty() { return None; }
    Some(Reasoning { id: descriptor["id"].as_str()?.into(), options })
}

fn model_options(selection: &Value) -> Vec<Value> {
    if let Some(options) = selection["options"].as_array() {
        return options.clone();
    }
    selection["options"].as_object().into_iter().flatten()
        .map(|(id, value)| json!({ "id": id, "value": value })).collect()
}

fn provider_logo(driver: &str) -> Image {
    thread_local! {
        static LOGOS: HashMap<&'static str, Image> = [
            ("claudeAgent", include_bytes!("../../../assets/icons/claude.png").as_slice()),
            ("codex", include_bytes!("../../../assets/icons/openai.png").as_slice()),
            ("antigravity", include_bytes!("../../../assets/icons/gemini.png").as_slice()),
            ("grok", include_bytes!("../../../assets/icons/grok.png").as_slice()),
            ("cursor", include_bytes!("../../../assets/icons/cursor.png").as_slice()),
        ].into_iter().map(|(id, png)| (id, super::decode_png(png))).collect();
    }
    LOGOS.with(|logos| logos.get(driver).cloned().unwrap_or_default())
}

#[derive(Clone, Copy, PartialEq)]
enum Picking {
    Thread,
    New,
}

/// A model-picker row: heading (provider name) or a choice (None = project default).
#[derive(Clone)]
enum Row {
    Heading,
    Choice(Option<Value>),
    Effort(Option<String>),
}

#[derive(Default)]
struct Model {
    cfg: Config,
    /// Bumped on every environment switch: answers for an older one are dropped.
    generation: u64,
    projects: Vec<Value>,
    project_id: String,
    threads: Vec<Value>,
    thread_id: String,
    thread_status: String,
    thread_model: Option<Value>,
    input: input::Input,
    providers: Vec<Provider>,
    new_choice: Option<Value>,
    picking: Option<Picking>,
    rows: Vec<Row>,
    reasoning_model: Option<Value>,
    conversation: Vec<ChatEntry>,
    expanded_work: HashSet<String>,
    collapsed_categories: HashSet<String>,
    /// Messages last shown (role, text) and our sent-but-not-yet-listed messages.
    shown: Vec<(bool, String, String, bool)>,
    pending: Vec<String>,
    shown_projects: Vec<T3Project>,
    shown_threads: Vec<T3Thread>,
    last_projects: Option<Instant>,
    last_poll: Option<Instant>,
    poll_revision: u64,
    busy_projects: bool,
    busy_poll: bool,
    error: Option<String>,
}

impl Model {
    fn env(&self) -> Env {
        self.cfg.envs.get(self.cfg.current).cloned().unwrap_or_default()
    }
}

thread_local! {
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
}

fn with_ui(f: impl FnOnce(&AppWindow)) {
    if let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) {
        f(&ui);
    }
}

fn with_state(f: impl FnOnce(&T3State)) {
    with_ui(|ui| f(&ui.global::<T3State>()));
}

fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}

fn visible() -> bool {
    let mut v = false;
    with_ui(|ui| v = ui.global::<AppState>().get_current() == "t3");
    v
}

/// Run `work` on a thread, then `done` on the UI thread — unless the environment
/// changed meanwhile.
fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + Send + 'static) {
    let generation = model(|m| m.generation);
    std::thread::spawn(move || {
        let r = work();
        let _ = slint::invoke_from_event_loop(move || {
            if model(|m| m.generation) == generation {
                done(r);
            }
        });
    });
}

fn show_host() {
    let (text, err, env_name) = model(|m| {
        let name = m.env().name;
        if name.is_empty() {
            return ("Add environment".into(), false, "T3 Code".into());
        }
        match &m.error {
            Some(e) => (format!("{name} · {e}"), true, name),
            None => {
                let running: i64 = m.projects.iter().filter_map(|p| p["running"].as_i64()).sum();
                let t = if m.busy_projects && m.projects.is_empty() {
                    format!("{name} · connecting…")
                } else if running > 0 {
                    format!("{name} · {running} running")
                } else {
                    name.clone()
                };
                (t, false, name)
            }
        }
    });
    with_state(|s| {
        s.set_host_text(text.into());
        s.set_host_error(err);
        s.set_error_detail(model(|m| m.error.clone()).unwrap_or_default().into());
        s.set_env_name(env_name.into());
    });
}

fn show_envs() {
    let items: Vec<T3Env> = model(|m| {
        m.cfg
            .envs
            .iter()
            .enumerate()
            .map(|(i, e)| T3Env {
                name: e.name.clone().into(),
                sub: e.url.clone().into(),
                current: i == m.cfg.current,
            })
            .collect()
    });
    with_state(|s| s.set_envs(ModelRc::new(VecModel::from(items))));
}

fn set_error(e: Option<String>) {
    model(|m| m.error = e);
    show_host();
}

// ---------------------------------------------------------------- fetching

fn fetch_projects() {
    let env = model(|m| {
        if m.busy_projects || m.cfg.envs.is_empty() {
            return None;
        }
        m.busy_projects = true;
        m.last_projects = Some(Instant::now());
        Some(m.env())
    });
    let Some(env) = env else { return };
    with_state(|s| s.set_loading(true));
    background(
        move || env.projects(),
        |r| {
            model(|m| m.busy_projects = false);
            with_state(|s| s.set_loading(false));
            match r {
                Ok(v) => {
                    let list = v["projects"].as_array().cloned().unwrap_or_default();
                    let pick = model(|m| {
                        m.projects = list;
                        m.error = None;
                        if m.project_id.is_empty() || !m.projects.iter().any(|p| p["id"] == m.project_id.as_str()) {
                            m.projects.first().and_then(|p| p["id"].as_str()).map(str::to_owned)
                        } else {
                            None
                        }
                    });
                    show_projects();
                    show_host();
                    if let Some(id) = pick {
                        select_project(id);
                    }
                }
                Err(e) => set_error(Some(e)),
            }
        },
    );
}

fn show_projects() {
    let (items, current) = model(|m| {
        let items: Vec<T3Project> = m
            .projects
            .iter()
            .map(|p| {
                let n = p["threads"].as_i64().unwrap_or(0);
                let when = ago(p["updatedAt"].as_str().unwrap_or(""));
                let mut sub = format!("{n} thread{}", if n == 1 { "" } else { "s" });
                if !when.is_empty() {
                    sub += &format!(" · {when}");
                }
                T3Project {
                    id: p["id"].as_str().unwrap_or("").into(),
                    title: p["title"].as_str().unwrap_or("").into(),
                    sub: sub.into(),
                    running: p["running"].as_i64().unwrap_or(0) as i32,
                }
            })
            .collect();
        let current = m.projects.iter().find(|p| p["id"] == m.project_id.as_str()).and_then(|p| p["title"].as_str()).unwrap_or("Projects").to_owned();
        (items, current)
    });
    let changed = model(|m| {
        let c = m.shown_projects != items;
        if c {
            m.shown_projects = items.clone();
        }
        c
    });
    with_state(|s| {
        if changed {
            s.set_projects(ModelRc::new(VecModel::from(items)));
        }
        if s.get_project_title() != current.as_str() {
            s.set_project_title(current.into());
        }
    });
}

enum ChatEntry {
    Message(ChatRow),
    Work { id: String, reasoning: Vec<ChatRow>, actions: Vec<ChatRow>, steps: usize },
}

struct ChatRow {
    user: bool,
    text: String,
    pixels: Option<Buf>,
    photo_key: Option<String>,
}

struct PhotoLoader<'a> {
    env: &'a Env,
    can_download: bool,
}

impl PhotoLoader<'_> {
    fn load(&mut self, asset: &Value) -> Option<Buf> {
        type Cache = HashMap<(String, String), (Instant, Option<Buf>)>;
        static PHOTOS: OnceLock<Mutex<Cache>> = OnceLock::new();
        let cache = PHOTOS.get_or_init(|| Mutex::new(HashMap::new()));
        let key = (self.env.url.clone(), asset.to_string());
        let cached = cache.lock().unwrap().get(&key).filter(|(at, image)| {
            image.is_some() || at.elapsed() < Duration::from_secs(60)
        }).cloned();
        if let Some((_, pixels)) = cached { return pixels; }
        if !self.can_download { return None; }
        self.can_download = false;
        let pixels = self.env.image(asset).ok().map(|photo| {
            Buf::clone_from_slice(photo.as_raw(), photo.width(), photo.height())
        });
        let mut cache = cache.lock().unwrap();
        if cache.len() >= 32
            && let Some(old) = cache.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone())
        {
            cache.remove(&old);
        }
        cache.insert(key, (Instant::now(), pixels.clone()));
        pixels
    }
}

fn work_slots<'a>(messages: &[Value], activity: &'a [Value]) -> Vec<(usize, String, Vec<&'a Value>)> {
    // The API returns the newest events first. Collect each turn in chronological order.
    let mut groups: Vec<(String, Vec<&Value>)> = Vec::new();
    for event in activity.iter().rev() {
        let id = event["runId"].as_str().unwrap_or("unlinked");
        if let Some((_, entries)) = groups.iter_mut().find(|(key, _)| key == id) {
            entries.push(event);
        } else {
            groups.push((id.into(), vec![event]));
        }
    }
    groups.into_iter().filter_map(|(id, events)| {
        let after_prompt = messages.iter().rposition(|m| m["role"] == "user" && m["runId"] == id)
            .map(|i| i + 1).unwrap_or(0);
        if let Some(reply) = messages.iter().enumerate().skip(after_prompt)
            .find(|(_, m)| m["role"] == "assistant" && m["runId"] == id)
        {
            return Some((reply.0, id, events));
        }
        let last_event = events.iter().filter_map(|e| e["at"].as_str()).filter(|s| !s.is_empty()).max();
        if after_prompt == 0 && last_event.zip(messages.first().and_then(|m| m["createdAt"].as_str()))
            .is_some_and(|(event, first)| event < first)
        {
            // This turn predates the portion of the conversation on screen.
            return None;
        }
        let slot = last_event.and_then(|at| messages.iter().enumerate().skip(after_prompt)
            .find(|(_, m)| m["createdAt"].as_str().is_some_and(|stamp| stamp >= at)).map(|(i, _)| i))
            .unwrap_or(messages.len());
        Some((slot, id, events))
    }).collect()
}

fn chat_rows(loader: &mut PhotoLoader, messages: &[Value], activity: &[Value], expanded: &HashSet<String>) -> Vec<ChatEntry> {
    let mut work = work_slots(messages, activity);
    let mut rows = Vec::new();
    for index in (0..=messages.len()).rev() {
        // Collect newest entries first to use the download budget on the latest image.
        if let Some(message) = messages.get(index) {
            let user = message["role"] == "user";
            let mut photos = Vec::new();
            for attachment in message["attachments"].as_array().into_iter().flatten().filter(|a| a["type"] == "image") {
                let Some(id) = attachment["id"].as_str() else { continue; };
                let pixels = loader.load(&json!({
                    "_tag": "attachment", "attachmentId": id, "disposition": "inline",
                }));
                let name = attachment["name"].as_str().unwrap_or("Image");
                let text = if pixels.is_some() { name.to_owned() } else { format!("Image · {name}") };
                photos.push(ChatEntry::Message(ChatRow { user, text, pixels, photo_key: Some(id.into()) }));
            }
            rows.extend(photos.into_iter().rev());
            let text = plain(message["text"].as_str().unwrap_or(""));
            if !text.is_empty() { rows.push(ChatEntry::Message(work_text(user, text))); }
        }
        for (_, id, events) in work.extract_if(.., |(slot, _, _)| *slot == index).collect::<Vec<_>>().into_iter().rev() {
            let mut reasoning = Vec::new();
            let mut actions = Vec::new();
            let mut steps = 0;
            for event in events {
                let body = plain(event["body"].as_str().unwrap_or(""));
                if event["reasoning"] == true {
                    if !body.is_empty() { reasoning.push(work_text(false, body)); }
                    continue;
                }
                steps += 1;
                let title = event["title"].as_str().unwrap_or("Tool");
                if let Some(command) = event["command"].as_str().filter(|c| !c.trim().is_empty()) {
                    // Raw, not plain(): markdown stripping would eat backticks and `**`.
                    let output = event["output"].as_str().unwrap_or("");
                    let pixels = code::render_command(title, command, output);
                    actions.push(ChatRow { user: false, text: format!("•  {title}\n{command}\n{output}"), pixels, photo_key: None });
                } else {
                    let text = if body.is_empty() { format!("•  {title}") } else { format!("•  {title}\n{body}") };
                    actions.push(work_text(false, text));
                }
                for photo in event["photos"].as_array().into_iter().flatten() {
                    let pixels = if expanded.contains(&id) { loader.load(photo) } else { None };
                    actions.push(ChatRow { user: false, text: "Tool image".into(), pixels, photo_key: Some(photo.to_string()) });
                }
            }
            if !reasoning.is_empty() || steps > 0 {
                rows.push(ChatEntry::Work { id, reasoning, actions, steps });
            }
        }
    }
    rows.reverse();
    rows
}

fn work_text(user: bool, text: String) -> ChatRow {
    let pixels = render_message(user, &text);
    ChatRow { user, text, pixels, photo_key: None }
}

impl ChatRow {
    fn message(&self, detail: bool) -> T3Msg {
        let photo = self.photo_key.is_some() && self.pixels.is_some();
        let pixels = self.pixels.clone().or_else(|| render_message(self.user, &self.text));
        let mut message = msg(self.user, self.text.clone(), false, pixels);
        message.photo = photo;
        message.key = self.photo_key.clone().unwrap_or_default().into();
        message.detail = detail;
        message
    }
}

fn publish_chat(anchor_bottom: bool) {
    let rows = model(|m| {
        let mut items = Vec::new();
        for row in &m.conversation {
            match row {
                ChatEntry::Message(row) => items.push(row.message(false)),
                ChatEntry::Work { id, reasoning, actions, steps } => {
                    let open = m.expanded_work.contains(id);
                    let title = if reasoning.is_empty() { "Activity" } else { "Reasoning" };
                    let text = if *steps > 0 {
                        let suffix = if *steps == 1 { "step" } else { "steps" };
                        format!("{title}  ·  {steps} {suffix}")
                    } else {
                        title.to_owned()
                    };
                    items.push(T3Msg {
                        text: text.into(),
                        activity_key: id.clone().into(),
                        expanded: open,
                        ..Default::default()
                    });
                    if open {
                        items.extend(reasoning.iter().map(|r| r.message(true)));
                        if !reasoning.is_empty() && !actions.is_empty() {
                            items.push(T3Msg { text: "Activity".into(), detail: true, section_label: true, ..Default::default() });
                        }
                        items.extend(actions.iter().map(|r| r.message(true)));
                    }
                }
            }
        }
        items.extend(m.pending.iter().map(|p| msg(true, p.clone(), true, render_message(true, p))));
        let key: Vec<_> = items.iter().map(|row| {
            (row.user, row.text.to_string(), format!("{}{}", row.activity_key, row.key), row.expanded || row.photo)
        }).collect();
        if key == m.shown { return None; }
        m.shown = key;
        Some(items)
    });
    if let Some(rows) = rows {
        with_state(|s| {
            s.set_messages(ModelRc::new(VecModel::from(rows)));
            if anchor_bottom { s.set_scroll_serial(s.get_scroll_serial() + 1); }
        });
    }
}

fn toggle_inline_activity(x: f32, y: f32) -> bool {
    let Some(key) = chat::work_at(x, y) else { return false; };
    model(|m| {
        if !m.expanded_work.remove(&key) {
            m.expanded_work.insert(key);
        }
    });
    publish_chat(false);
    fetch_poll();
    true
}

fn fetch_poll() {
    let job = model(|m| {
        if m.busy_poll || m.project_id.is_empty() {
            return None;
        }
        m.busy_poll = true;
        m.last_poll = Some(Instant::now());
        m.poll_revision += 1;
        Some((m.env(), m.project_id.clone(), m.thread_id.clone(), m.expanded_work.clone(), m.poll_revision))
    });
    let Some((env, project, thread, expanded, revision)) = job else { return };
    background(
        move || {
            let r = env.poll(&project, &thread, MESSAGES);
            let mut images = PhotoLoader { env: &env, can_download: true };
            let rendered = r.as_ref().ok().and_then(|v| {
                let show = &v["show"];
                let messages = show["messages"].as_array()?;
                let activity = show["activity"].as_array().map(Vec::as_slice).unwrap_or_default();
                Some(chat_rows(&mut images, messages, activity, &expanded))
            });
            (project, thread, r, rendered)
        },
        move |(project, thread, r, rendered)| {
            if model(|m| m.poll_revision != revision) {
                return;
            }
            model(|m| m.busy_poll = false);
            with_state(|s| s.set_threads_loading(false));
            if model(|m| m.project_id != project) {
                return;
            }
            match r {
                Ok(v) => {
                    if let Some(list) = v["threads"].as_array() {
                        model(|m| m.threads = list.clone());
                        show_threads();
                        set_error(None);
                    } else if let Some(e) = v["threadsError"].as_str() {
                        set_error(Some(e.to_owned()));
                    }
                    if model(|m| m.thread_id == thread) && !thread.is_empty() {
                        with_state(|s| s.set_messages_loading(false));
                        if let (Some(show), Some(msgs)) = (v.get("show"), rendered) {
                            show_thread(show, msgs);
                        } else if let Some(e) = v["showError"].as_str() {
                            with_state(|s| s.set_notice(e.into()));
                        }
                    }
                }
                Err(e) => set_error(Some(e)),
            }
        },
    );
}

fn thread_group(thread: &Value) -> &'static str {
    match (thread["status"].as_str(), thread["settled"].as_bool()) {
        (Some("waiting"), _) => "Needs input",
        (Some("running"), _) => "Working",
        (_, Some(true)) => "Settled",
        (Some("completed"), _) => "Done",
        (Some("failed" | "interrupted"), _) => "Stopped",
        _ => "Ready",
    }
}

fn show_threads() {
    let items: Vec<T3Thread> = model(|m| {
        let mut rows = Vec::new();
        for group in ["Needs input", "Working", "Done", "Ready", "Stopped", "Settled"] {
            let threads: Vec<_> = m.threads.iter().filter(|t| thread_group(t) == group).collect();
            if threads.is_empty() { continue; }
            let collapsed = m.collapsed_categories.contains(group);
            rows.push(T3Thread {
                title: group.into(), section: true, collapsed, count: threads.len() as i32, ..Default::default()
            });
            if collapsed { continue; }
            rows.extend(threads.into_iter().map(|t| {
                let (status, _) = status_text(t["status"].as_str().unwrap_or(""), 0);
                let name = model_name(t["model"].as_str().unwrap_or(""));
                let when = ago(t["updatedAt"].as_str().unwrap_or(""));
                let sub = [name, when].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                T3Thread {
                    id: t["threadId"].as_str().unwrap_or("").into(),
                    title: t["title"].as_str().unwrap_or("Untitled").into(),
                    sub: sub.into(), status: status.into(), ..Default::default()
                }
            }));
        }
        rows
    });
    let changed = model(|m| {
        let c = m.shown_threads != items;
        if c {
            m.shown_threads = items.clone();
        }
        c
    });
    if changed {
        with_state(|s| s.set_threads(ModelRc::new(VecModel::from(items))));
    }
}

fn show_thread(v: &Value, rows: Vec<ChatEntry>) {
    input::update(&v["input"]);
    let t = &v["thread"];
    let (status, label) = status_text(t["status"].as_str().unwrap_or(""), t["pendingRequestCount"].as_i64().unwrap_or(0));
    let provider = t["providerInstanceId"].as_str().unwrap_or("").to_owned();
    let selection = t["modelSelection"].clone();
    let model_label = selection_label(&selection);
    let first = model(|m| {
        let mut delivered = rows.iter().filter_map(|row| match row {
            ChatEntry::Message(row) if row.user && row.photo_key.is_none() => Some(row.text.trim()),
            _ => None,
        }).collect::<Vec<_>>();
        m.pending.retain(|p| {
            if let Some(i) = delivered.iter().position(|text| *text == p.trim()) {
                delivered.swap_remove(i);
                false
            } else {
                true
            }
        });
        m.thread_status = status.clone();
        if !provider.is_empty() { m.thread_model = Some(selection); }
        let first = m.conversation.is_empty() && m.shown.is_empty();
        m.conversation = rows;
        first
    });
    with_state(|s| {
        let set = |cur: slint::SharedString, new: &str, f: &dyn Fn(slint::SharedString)| {
            if cur != new { f(new.into()); }
        };
        set(s.get_title(), t["title"].as_str().unwrap_or(""), &|v| s.set_title(v));
        set(s.get_status(), &status, &|v| s.set_status(v));
        set(s.get_status_text(), &label, &|v| s.set_status_text(v));
        set(s.get_model_label(), &model_label, &|v| s.set_model_label(v));
    });
    publish_chat(first);
}

fn model_label(provider: &str, slug: &str) -> String {
    let named = model(|m| {
        m.providers.iter().find(|p| p.id == provider).and_then(|p| p.models.iter().find(|item| item.id == slug).map(|item| item.name.clone()))
    });
    let name = named.filter(|n| n != slug).unwrap_or_else(|| model_name(slug));
    if name.is_empty() { "Model".into() } else { name }
}

fn selection_label(selection: &Value) -> String {
    let provider = selection["instanceId"].as_str().unwrap_or("");
    let slug = selection["model"].as_str().unwrap_or("");
    let name = model_label(provider, slug);
    let options = model_options(selection);
    let effort = model(|m| m.providers.iter().find(|p| p.id == provider)
        .and_then(|p| p.models.iter().find(|item| item.id == slug))
        .and_then(|item| item.reasoning.as_ref())
        .and_then(|reasoning| {
            let id = options.iter().find(|option| option["id"] == reasoning.id)?["value"].as_str()?;
            reasoning.options.iter().find(|(value, _)| value == id).map(|(_, label)| label.clone())
        }));
    effort.map_or_else(|| name.clone(), |effort| format!("{name} · {effort}"))
}

// ---------------------------------------------------------------- selection

fn select_project(id: String) {
    let same = model(|m| {
        let same = m.project_id == id;
        m.project_id = id.clone();
        if !same {
            m.threads.clear();
            m.shown_threads.clear();
            m.thread_id.clear();
        }
        same
    });
    if !same {
        input::clear();
    }
    with_state(|s| {
        s.set_project_id(id.clone().into());
        if s.get_left() != "threads" {
            crate::platform::request_transition();
            s.set_left("threads".into());
        }
        if !same {
            s.set_threads(ModelRc::default());
            s.set_threads_loading(true);
            s.set_thread_id("".into());
            if matches!(s.get_right().as_str(), "thread" | "new" | "models" | "reasoning") {
                s.set_right("".into());
            }
        }
    });
    show_projects();
    if !same {
        fetch_poll();
    }
}

fn select_thread(id: String) {
    input::save_draft();
    if !model(|m| m.thread_id == id) {
        input::clear();
    }
    model(|m| {
        m.thread_id = id.clone();
        m.shown.clear();
        m.pending.clear();
        m.thread_status.clear();
        m.thread_model = None;
        m.conversation.clear();
        m.expanded_work.clear();
    });
    let row = model(|m| m.threads.iter().find(|t| t["threadId"] == id.as_str()).cloned());
    with_state(|s| {
        crate::platform::request_transition();
        s.set_thread_id(id.clone().into());
        s.set_right("thread".into());
        s.set_keyboard_open(false);
        s.set_notice("".into());
        s.set_messages(ModelRc::default());
        s.set_scroll_serial(s.get_scroll_serial() + 1);
        s.set_messages_loading(true);
        if let Some(t) = &row {
            let (status, label) = status_text(t["status"].as_str().unwrap_or(""), 0);
            s.set_title(t["title"].as_str().unwrap_or("").into());
            s.set_status(status.into());
            s.set_status_text(label.into());
            s.set_model_label(selection_label(&t["modelSelection"]).into());
        }
    });
    // Restart the poll right away for the new thread (a running one is fine to drop).
    model(|m| m.busy_poll = false);
    fetch_poll();
}

fn new_thread() {
    input::clear();
    model(|m| {
        m.thread_id.clear();
        m.shown.clear();
        m.pending.clear();
        m.conversation.clear();
        m.expanded_work.clear();
    });
    let label = model(|m| m.new_choice.clone()).map(|selection| selection_label(&selection)).unwrap_or_else(|| "Project default model".into());
    with_state(|s| {
        crate::platform::request_transition();
        s.set_thread_id("".into());
        s.set_right("new".into());
        s.set_left("threads".into());
        s.set_messages(ModelRc::default());
        s.set_status("".into());
        s.set_notice("".into());
        s.set_new_model_label(label.into());
        s.set_focus("draft".into());
        s.set_keyboard_open(true);
    });
    fetch_models(false);
}

fn send() {
    let mut job = None;
    with_state(|s| {
        let text = s.get_draft().trim().to_owned();
        if text.is_empty() || s.get_sending() || s.get_changing_model() {
            return;
        }
        let new = s.get_right() == "new";
        let (env, project, thread, choice) = model(|m| (m.env(), m.project_id.clone(), m.thread_id.clone(), m.new_choice.clone()));
        if !new && thread.is_empty() {
            return;
        }
        // Instant feedback: the message appears (dimmed) and the box clears.
        s.set_sending(true);
        s.set_notice("".into());
        s.set_draft("".into());
        s.set_keyboard_open(false);
        let b = render_message(true, &text);
        let mut items: Vec<T3Msg> = (0..s.get_messages().row_count()).filter_map(|i| s.get_messages().row_data(i)).collect();
        items.push(msg(true, text.clone(), true, b));
        s.set_messages(ModelRc::new(VecModel::from(items)));
        s.set_scroll_serial(s.get_scroll_serial() + 1);
        if !new {
            model(|m| m.pending.push(text.clone()));
        }
        job = Some((env, project, thread, new, text, choice));
    });
    let Some((env, project, thread, new, text, choice)) = job else { return };
    background(
        move || {
            if new {
                env.start(&project, &text, choice).map_err(|e| (e, text))
            } else {
                env.send(&thread, &text).map(|_| thread.clone()).map_err(|e| (e, text))
            }
        },
        move |r| {
            with_state(|s| s.set_sending(false));
            match r {
                Ok(id) => {
                    if new && !id.is_empty() {
                        select_thread(id);
                    } else {
                        model(|m| {
                            m.busy_poll = false;
                            m.last_poll = None;
                        });
                        fetch_poll();
                    }
                }
                Err((e, text)) => {
                    model(|m| m.pending.retain(|p| p != &text));
                    with_state(|s| {
                        // Give the text back so nothing is lost.
                        s.set_draft(text.into());
                        s.set_notice(format!("Not sent: {e}").into());
                        let items: Vec<T3Msg> = (0..s.get_messages().row_count()).filter_map(|i| s.get_messages().row_data(i)).filter(|m| !m.pending).collect();
                        s.set_messages(ModelRc::new(VecModel::from(items)));
                    });
                }
            }
        },
    );
}

// ---------------------------------------------------------------- models

fn fetch_models(open_after: bool) {
    let (env, have) = model(|m| (m.env(), !m.providers.is_empty()));
    if have {
        if open_after {
            show_choices();
        }
        return;
    }
    if open_after {
        with_state(|s| {
            s.set_choices(ModelRc::default());
            s.set_choices_note("Loading models…".into());
        });
    }
    background(
        move || env.models(),
        move |r| match r {
            Ok(v) => {
                let providers: Vec<Provider> = v["providers"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|p| Provider {
                                id: p["id"].as_str().unwrap_or("").into(),
                                name: p["name"].as_str().unwrap_or("").into(),
                                driver: p["driver"].as_str().unwrap_or("").into(),
                                models: p["models"]
                                    .as_array()
                                    .map(|ms| {
                                        ms.iter()
                                            .map(|m| {
                                                let id = m["id"].as_str().unwrap_or("").to_owned();
                                                let n = m["name"].as_str().unwrap_or("");
                                                let name = if n.is_empty() || n == id { model_name(&id) } else { n.to_owned() };
                                                ProviderModel { id, name, reasoning: reasoning(m) }
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                model(|m| m.providers = providers);
                if open_after {
                    show_choices();
                }
            }
            Err(e) => with_state(|s| s.set_choices_note(format!("Couldn't load models: {e}").into())),
        },
    );
}

fn open_models() {
    let mut busy = false;
    with_state(|s| busy = s.get_changing_model());
    if busy { return; }
    let picking = with_right(|r| if r == "new" { Picking::New } else { Picking::Thread });
    model(|m| m.picking = Some(picking));
    with_state(|s| {
        crate::platform::request_transition();
        s.set_keyboard_open(false);
        s.set_choices_title("Choose a model".into());
        s.set_right("models".into());
    });
    fetch_models(true);
}

fn with_right<R>(f: impl FnOnce(&str) -> R) -> R {
    let mut r = String::new();
    with_state(|s| r = s.get_right().to_string());
    f(&r)
}

fn show_choices() {
    let (rows, items) = model(|m| {
        let picking = m.picking.unwrap_or(Picking::Thread);
        let current = if picking == Picking::New { m.new_choice.as_ref() } else { m.thread_model.as_ref() };
        let mut rows = Vec::new();
        let mut items = Vec::new();
        if picking == Picking::New {
            rows.push(Row::Choice(None));
            items.push(T3Choice { label: "Project default".into(), on: current.is_none(), ..Default::default() });
        }
        for p in &m.providers {
            rows.push(Row::Heading);
            items.push(T3Choice { heading: true, label: p.name.clone().into(), logo: provider_logo(&p.driver), ..Default::default() });
            for item in &p.models {
                let on = current.is_some_and(|selection| selection["instanceId"] == p.id && selection["model"] == item.id);
                let selection = if on { current.unwrap().clone() } else { json!({ "instanceId": p.id, "model": item.id }) };
                rows.push(Row::Choice(Some(selection)));
                items.push(T3Choice { label: item.name.clone().into(), on, next: item.reasoning.is_some(), ..Default::default() });
            }
        }
        (rows, items)
    });
    model(|m| m.rows = rows);
    with_state(|s| {
        s.set_choices_note(if items.is_empty() { "No models available".into() } else { "".into() });
        s.set_choices(ModelRc::new(VecModel::from(items)));
    });
}

fn choose(i: usize) {
    let row = model(|m| m.rows.get(i).cloned());
    match row {
        Some(Row::Choice(Some(selection))) => {
            let effort = model(|m| {
                let p = m.providers.iter().find(|p| selection["instanceId"] == p.id)?;
                let current = p.models.iter().find(|item| selection["model"] == item.id)?;
                let reasoning = current.reasoning.as_ref()?;
                let options = model_options(&selection);
                let chosen = options.iter().find(|option| option["id"] == reasoning.id)
                    .and_then(|option| option["value"].as_str());
                let mut rows = vec![Row::Effort(None)];
                let mut items = vec![T3Choice { label: "Model default".into(), on: chosen.is_none(), ..Default::default() }];
                for (id, label) in &reasoning.options {
                    rows.push(Row::Effort(Some(id.clone())));
                    items.push(T3Choice { label: label.clone().into(), on: chosen == Some(id.as_str()), ..Default::default() });
                }
                Some((current.name.clone(), rows, items))
            });
            if let Some((name, rows, items)) = effort {
                model(|m| {
                    m.reasoning_model = Some(selection);
                    m.rows = rows;
                });
                with_state(|s| {
                    s.set_choices_title("Reasoning effort".into());
                    s.set_choices_note(name.into());
                    s.set_choices(ModelRc::new(VecModel::from(items)));
                    s.set_right("reasoning".into());
                });
            } else {
                apply_selection(Some(selection));
            }
        }
        Some(Row::Choice(None)) => apply_selection(None),
        Some(Row::Effort(effort)) => {
            let selection = model(|m| {
                let mut selection = m.reasoning_model.take()?;
                let provider = m.providers.iter().find(|p| selection["instanceId"] == p.id)?;
                let item = provider.models.iter().find(|item| selection["model"] == item.id)?;
                let control = &item.reasoning.as_ref()?.id;
                let mut options = model_options(&selection);
                options.retain(|option| option["id"] != *control);
                if let Some(effort) = effort {
                    options.push(json!({ "id": control, "value": effort }));
                }
                selection["options"] = json!(options);
                Some(selection)
            });
            if selection.is_some() {
                apply_selection(selection);
            }
        }
        _ => {}
    }
}

fn apply_selection(selection: Option<Value>) {
    let (picking, env, thread) = model(|m| (m.picking, m.env(), m.thread_id.clone()));
    let label = selection.as_ref().map(selection_label).unwrap_or_else(|| "Project default model".into());
    if picking == Some(Picking::New) {
        model(|m| m.new_choice = selection);
        with_state(|s| {
            s.set_new_model_label(label.into());
            s.set_right("new".into());
        });
    } else if let Some(selection) = selection {
        with_state(|s| {
            s.set_right("thread".into());
            s.set_notice("".into());
            s.set_changing_model(true);
        });
        let target = thread.clone();
        background(
            move || env.configure(&target, selection.clone()).map(|_| selection),
            move |result| {
                with_state(|s| s.set_changing_model(false));
                if !model(|m| m.thread_id == thread) { return; }
                match result {
                    Ok(selection) => {
                        model(|m| m.thread_model = Some(selection));
                        with_state(|s| s.set_model_label(label.into()));
                        fetch_poll();
                    }
                    Err(e) => with_state(|s| s.set_notice(format!("Model not changed: {e}").into())),
                }
            },
        );
    }
}

fn usage_window(kind: &str, windows: &[Value]) -> T3UsageWindow {
    let fallback = if kind == "session" { "Session" } else { "Weekly" };
    let Some(window) = windows.iter().filter(|w| w["kind"] == kind)
        .find(|w| w["usedPercent"].is_number()) else {
        return T3UsageWindow { label: fallback.into(), ..Default::default() };
    };
    let remaining = (100.0 - window["usedPercent"].as_f64().unwrap()).clamp(0.0, 100.0);
    let resets = window["resetsAt"].as_str().and_then(parse_time).map(|reset| {
        let mins = (reset - now_secs() + 59) / 60;
        match mins {
            ..=0 => "Reset due".into(),
            1..=59 => format!("Resets in {mins}m"),
            60..=1439 => format!("Resets in {}h {}m", mins / 60, mins % 60),
            _ => format!("Resets in {}d {}h", mins / 1440, (mins / 60) % 24),
        }
    }).unwrap_or_default();
    T3UsageWindow {
        label: window["label"].as_str().unwrap_or(fallback).into(),
        remaining: remaining as f32,
        available: true,
        resets: resets.into(),
    }
}

fn show_usage(providers: Value) {
    let accounts: Vec<_> = providers.as_array().into_iter().flatten()
        .filter(|p| p["enabled"] == true && p["installed"] != false)
        .filter_map(|p| {
            let name = p["displayName"].as_str().or_else(|| p["driver"].as_str())?;
            let limits = &p["usageLimits"];
            let windows = limits["windows"].as_array().map(Vec::as_slice).unwrap_or_default();
            let mut scopes: Vec<Vec<Value>> = Vec::new();
            for window in windows.iter().filter(|w| matches!(w["kind"].as_str(), Some("session" | "weekly"))) {
                if let Some(scope) = scopes.iter_mut().find(|scope| {
                    scope[0]["modelIds"] == window["modelIds"] && scope[0]["providerIds"] == window["providerIds"]
                        && !scope.iter().any(|item| item["kind"] == window["kind"])
                }) {
                    scope.push(window.clone());
                } else {
                    scopes.push(vec![window.clone()]);
                }
            }
            if scopes.is_empty() { scopes.push(Vec::new()); }
            Some(scopes.into_iter().map(|scope| {
                T3UsageAccount {
                    label: name.into(),
                    logo: provider_logo(p["driver"].as_str().unwrap_or("")),
                    stale: limits["unavailable"]["reason"] == "probeFailed",
                    session: usage_window("session", &scope),
                    weekly: usage_window("weekly", &scope),
                }
            }).collect::<Vec<_>>())
        }).flatten().collect();
    with_state(|s| {
        s.set_usage_note(if accounts.is_empty() { "No provider limits available".into() } else { "".into() });
        s.set_usage_accounts(ModelRc::new(VecModel::from(accounts)));
    });
}

fn open_usage() {
    if with_right(|r| r == "usage") {
        close_panel();
        return;
    }
    let env = model(|m| m.env());
    with_state(|s| {
        crate::platform::request_transition();
        s.set_keyboard_open(false);
        s.set_right("usage".into());
        s.set_usage_accounts(ModelRc::default());
        s.set_usage_note("Loading limits…".into());
    });
    background(move || env.usage(), |r| match r {
        Ok(providers) => show_usage(providers),
        Err(e) => with_state(|s| s.set_usage_note(format!("Couldn't load limits: {e}").into())),
    });
}

// ---------------------------------------------------------------- environments & projects

fn reset_for_env() {
    input::clear();
    model(|m| {
        m.generation += 1;
        m.projects.clear();
        m.project_id.clear();
        m.threads.clear();
        m.thread_id.clear();
        m.providers.clear();
        m.new_choice = None;
        m.shown.clear();
        m.pending.clear();
        m.shown_projects.clear();
        m.shown_threads.clear();
        m.busy_poll = false;
        m.busy_projects = false;
        m.error = None;
        m.conversation.clear();
        m.expanded_work.clear();
        m.reasoning_model = None;
    });
    with_state(|s| {
        crate::platform::request_transition();
        s.set_projects(ModelRc::default());
        s.set_threads(ModelRc::default());
        s.set_project_id("".into());
        s.set_changing_model(false);
        s.set_project_title("Projects".into());
        s.set_thread_id("".into());
        s.set_left("threads".into());
        s.set_right("".into());
        s.set_keyboard_open(false);
    });
    show_envs();
    show_host();
    fetch_projects();
}

fn select_env(i: usize) {
    let changed = model(|m| {
        if i >= m.cfg.envs.len() || i == m.cfg.current {
            return false;
        }
        m.cfg.current = i;
        if let Err(e) = save_config(&m.cfg) {
            eprintln!("t3: failed to save environments: {e}");
        }
        true
    });
    if changed {
        reset_for_env();
    } else {
        with_state(|s| s.set_left("threads".into()));
    }
}

fn remove_env(i: usize) {
    model(|m| {
        if i < m.cfg.envs.len() && i != m.cfg.current {
            m.cfg.envs.remove(i);
            if m.cfg.current > i {
                m.cfg.current -= 1;
            }
            if let Err(e) = save_config(&m.cfg) {
                eprintln!("t3: failed to save environments: {e}");
            }
        }
    });
    show_envs();
}

fn open_form(right: &str, focus: &str) {
    with_state(|s| {
        crate::platform::request_transition();
        s.set_right(right.into());
        s.set_form_status("".into());
        s.set_form_error(false);
        s.set_form_busy(false);
        s.set_f_name("".into());
        s.set_f_pairing_link("".into());
        s.set_f_path("".into());
        s.set_f_title("".into());
        s.set_focus(focus.into());
        s.set_keyboard_open(true);
    });
}

fn open_add_env() {
    open_form("add-env", "name");
    with_state(|s| s.set_keyboard_open(false));
}

fn form_result(ok: bool, text: String) {
    with_state(|s| {
        s.set_form_busy(false);
        s.set_form_error(!ok);
        s.set_form_status(text.into());
    });
}

fn submit_env() {
    let mut job = None;
    with_state(|s| {
        if s.get_form_busy() {
            return;
        }
        let name = s.get_f_name().trim().to_owned();
        let link = s.get_f_pairing_link().trim().to_owned();
        if name.is_empty() || link.is_empty() {
            form_result(false, "Enter a name and the T3 pairing URL.".into());
            return;
        }
        s.set_form_busy(true);
        s.set_form_error(false);
        s.set_form_status("Pairing with T3 Code…".into());
        s.set_keyboard_open(false);
        job = Some((name, link));
    });
    let Some((name, link)) = job else { return };
    std::thread::spawn(move || {
        let result = Env::pair(name, &link);
        let _ = slint::invoke_from_event_loop(move || {
            let paired = result.and_then(|env| model(|m| {
                let mut cfg = m.cfg.clone();
                cfg.current = cfg.envs.iter().position(|e| e.name == env.name).unwrap_or(cfg.envs.len());
                if cfg.current == cfg.envs.len() {
                    cfg.envs.push(env);
                } else {
                    cfg.envs[cfg.current] = env;
                }
                save_config(&cfg).map_err(|e| format!("Could not save T3 pairing: {e}"))?;
                m.cfg = cfg;
                Ok(())
            }));
            match paired {
                Ok(()) => {
                    with_state(|s| s.set_f_pairing_link("".into()));
                    reset_for_env();
                }
                Err(e) => form_result(false, e),
            }
        });
    });
}

fn submit_project() {
    let mut job = None;
    with_state(|s| {
        let path = s.get_f_path().trim().to_owned();
        let title = s.get_f_title().trim().to_owned();
        if path.is_empty() {
            s.set_form_error(true);
            s.set_form_status("Enter the folder's path.".into());
            return;
        }
        s.set_form_busy(true);
        s.set_form_error(false);
        s.set_form_status("Adding…".into());
        s.set_keyboard_open(false);
        job = Some((path, title));
    });
    let Some((path, title)) = job else { return };
    let env = model(|m| m.env());
    background(
        move || env.add_project(&path, &title),
        |r| match r {
            Ok(_) => {
                form_result(true, "Added. It's in the project list now.".into());
                with_state(|s| s.set_left("projects".into()));
                model(|m| m.busy_projects = false);
                fetch_projects();
            }
            Err(e) => form_result(false, e),
        },
    );
}

fn close_panel() {
    input::save_draft();
    if with_right(|r| r == "reasoning") {
        with_state(|s| {
            s.set_choices_title("Choose a model".into());
            s.set_right("models".into());
        });
        show_choices();
        return;
    }
    let has_thread = model(|m| !m.thread_id.is_empty());
    with_state(|s| {
        crate::platform::request_transition();
        s.set_keyboard_open(false);
        s.set_focus("draft".into());
        let back = match s.get_right().as_str() {
            "models" if model(|m| m.picking) == Some(Picking::New) => "new",
            _ if has_thread => "thread",
            _ => "",
        };
        s.set_right(back.into());
    });
}

fn refresh() {
    model(|m| {
        m.busy_projects = false;
        m.busy_poll = false;
    });
    fetch_projects();
    fetch_poll();
}

/// Once a second while visible: refresh whatever is due.
fn tick() {
    if !visible() {
        return;
    }
    let due = |last: Option<Instant>, every: Duration| last.is_none_or(|t| t.elapsed() >= every);
    let (p, q) = model(|m| {
        let every = if matches!(m.thread_status.as_str(), "running" | "waiting") || !m.pending.is_empty() { POLL_RUNNING } else { POLL_IDLE };
        (due(m.last_projects, PROJECTS_EVERY), due(m.last_poll, every))
    });
    if p {
        fetch_projects();
    }
    if q {
        fetch_poll();
    }
}

// ---------------------------------------------------------------- for Sloppy Deck

/// A thread that is working or waiting for an answer.
#[derive(Clone, PartialEq)]
pub(crate) struct Agent {
    pub project: String,
    pub title: String,
    pub waiting: bool,
}

/// Working and waiting threads of the current environment; None: not connected.
pub(crate) fn agents() -> Option<Vec<Agent>> {
    model(|m| {
        if m.cfg.envs.is_empty() || m.error.is_some() || m.last_projects.is_none() || (m.busy_projects && m.projects.is_empty()) {
            return None;
        }
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        Some(m.projects.iter().flat_map(|p| {
            p["active"].as_array().into_iter().flatten().map(|t| Agent { project: text(&p["title"]), title: text(&t["title"]), waiting: t["status"] == "waiting" })
        }).collect())
    })
}

/// Read the project list again if it is older than `age` (the page only polls while open).
pub(crate) fn refresh_agents(age: Duration) {
    if model(|m| m.last_projects.is_none_or(|t| t.elapsed() >= age)) {
        fetch_projects();
    }
}

// ---------------------------------------------------------------- wiring

pub struct Handle {
    _poll: Rc<Timer>,
}

impl Handle {
    pub fn opened(&self) {
        if model(|m| m.cfg.envs.is_empty()) {
            with_state(|s| s.set_left("envs".into()));
            if !with_right(|r| r == "add-env") {
                open_add_env();
            }
        } else if model(|m| m.projects.is_empty()) {
            fetch_projects();
        } else {
            refresh();
        }
    }
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) -> Handle {
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    model(|m| m.cfg = load_config());
    let s = ui.global::<T3State>();
    crate::platform::overlay::set_hook(chat::hook);
    show_envs();
    show_host();

    let poll = Rc::new(Timer::default());
    poll.start(TimerMode::Repeated, TICK, tick);
    {
        let poll = poll.clone();
        screen.on_change(move |on| if on { poll.restart() } else { poll.stop() });
    }

    s.on_select_env(|i| select_env(i.max(0) as usize));
    s.on_remove_env(|i| remove_env(i.max(0) as usize));
    s.on_select_project(|id| select_project(id.to_string()));
    s.on_select_thread(|id| select_thread(id.to_string()));
    s.on_new_thread(new_thread);
    s.on_send(send);
    input::wire(&s);
    s.on_refresh(refresh);
    s.on_open_models(open_models);
    s.on_choose(|i| choose(i.max(0) as usize));
    s.on_open_usage(open_usage);
    s.on_toggle_inline_activity(toggle_inline_activity);
    s.on_toggle_category(|group| {
        model(|m| {
            if !m.collapsed_categories.remove(group.as_str()) {
                m.collapsed_categories.insert(group.to_string());
            }
        });
        show_threads();
    });
    s.on_open_add_env(open_add_env);
    s.on_open_add_project(|| open_form("add-project", "path"));
    s.on_submit_env(submit_env);
    s.on_submit_project(submit_project);
    s.on_close_panel(close_panel);
    s.on_remove_last(|t| {
        let mut t = t.to_string();
        t.pop();
        t.into()
    });
    Handle { _poll: poll }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models() {
        assert_eq!(model_name("claude-opus-5-5"), "Claude Opus 5.5");
        assert_eq!(model_name("gpt-6.2-sol"), "GPT-6.2 Sol");
        assert_eq!(model_name("claude-haiku-5-5"), "Claude Haiku 5.5");
    }

    #[test]
    fn activity_stays_between_the_prompt_and_reply_for_its_turn() {
        let messages = [
            json!({"role":"user","runId":"one","createdAt":"01"}),
            json!({"role":"assistant","runId":"one","createdAt":"04"}),
            json!({"role":"user","runId":"two","createdAt":"05"}),
        ];
        let activity = [
            json!({"runId":"two","at":"06","title":"Read file"}),
            json!({"runId":"one","at":"03","title":"Command"}),
            json!({"runId":"one","at":"02","reasoning":true,"title":"Reasoning"}),
            json!({"runId":"older","at":"00","title":"Old command"}),
        ];
        let slots = work_slots(&messages, &activity);
        assert_eq!(slots.len(), 2);
        assert_eq!((slots[0].0, slots[0].1.as_str()), (1, "one"));
        assert_eq!(slots[0].2.iter().map(|e| e["title"].as_str().unwrap()).collect::<Vec<_>>(),
            ["Reasoning", "Command"]);
        assert_eq!((slots[1].0, slots[1].1.as_str()), (3, "two"));
    }

    #[test]
    fn expanded_activity_follows_reasoning_in_the_conversation() {
        model(|m| {
            *m = Model::default();
            m.conversation.push(ChatEntry::Work {
                id: "turn".into(),
                reasoning: vec![work_text(false, "Reasoning summary".into())],
                actions: vec![work_text(false, "Read a file".into())],
                steps: 1,
            });
        });
        publish_chat(false);
        assert_eq!(model(|m| m.shown.len()), 1);
        model(|m| { m.expanded_work.insert("turn".into()); });
        publish_chat(false);
        assert_eq!(model(|m| m.shown.iter().map(|(_, label, _, _)| label.clone()).collect::<Vec<_>>()),
            ["Reasoning  ·  1 step", "Reasoning summary", "Activity", "Read a file"]);
    }

    #[test]
    fn separates_completed_settled_and_attention_states() {
        assert_eq!(thread_group(&json!({"status": "completed"})), "Done");
        assert_eq!(thread_group(&json!({"status": "completed", "settled": true})), "Settled");
        assert_eq!(thread_group(&json!({"status": "waiting", "settled": true})), "Needs input");
        assert_eq!(thread_group(&json!({"status": "running"})), "Working");
    }

    #[test]
    fn uses_reported_effort_and_remaining_quota() {
        let advertised = json!({"options": [
            {"type": "select", "id": "custom", "role": "reasoning", "options": [
                {"id": "ultra", "label": "Ultra"}
            ]}
        ]});
        let effort = reasoning(&advertised).unwrap();
        assert_eq!(effort.id, "custom");
        assert_eq!(effort.options, [("ultra".into(), "Ultra".into())]);
        let week = json!({"kind": "weekly", "usedPercent": 72.5});
        let window = usage_window("weekly", &[week.clone()]);
        assert!(window.available);
        assert_eq!(window.remaining, 27.5);
        assert!(!usage_window("session", &[week]).available);
    }

    #[test]
    fn markdown() {
        assert_eq!(plain("**Hi** see [a.rs](/x/a.rs:3) and `x`"), "Hi see a.rs and x");
        assert_eq!(plain("## Title\n- one\n  - two"), "Title\n• one\n  • two");
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("1970-01-02T00:00:01.000Z"), Some(86401));
        assert_eq!(parse_time("2026-11-29T02:35:34.807Z"), Some(1795919734));
    }

}
