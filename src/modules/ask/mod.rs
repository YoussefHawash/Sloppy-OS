//! Ask Sloppy: the assistant. A request is typed or spoken, the PC turns speech into text
//! (Whisper) and answers with Claude Code (pc/sloppy_link.py), and the answer can only name
//! steps the Deck already has (deck/step.rs). They are checked here before anything runs:
//! sleeping a computer and PC commands wait for a tap, new buttons are shown before they are added.

mod voice;

use crate::modules::deck::step::{self, Step};
use crate::modules::deck::world::World;
use crate::modules::deck::{self, Button, icons, link, run};
use crate::platform::power::ScreenPower;
use crate::{AppWindow, AskLine, AskMsg, AskState};
use base64::Engine;
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Turns sent along with a request, and kept on screen.
const REMEMBERED: usize = 10;
const KEPT: usize = 40;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Waiting,
    Done,
    Failed,
}

struct Line {
    text: String,
    icon: &'static str,
    state: State,
}

/// Something that waits for a tap.
enum Offer {
    Run(Vec<Step>),
    Button(Button),
    Page(String, Vec<Button>),
}

struct Msg {
    id: i32,
    user: bool,
    error: bool,
    text: String,
    lines: Vec<Line>,
    offer: Option<Offer>,
    /// What became of the offer.
    note: String,
}

#[derive(Default)]
struct Model {
    msgs: Vec<Msg>,
    next_id: i32,
    /// Bumped by Clear: answers to older requests are dropped.
    generation: u64,
    busy: bool,
    stop: Option<Arc<AtomicBool>>,
}

thread_local! {
    static UI: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static MODEL: RefCell<Model> = RefCell::new(Model::default());
}

fn model<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(&mut m.borrow_mut()))
}

fn with_ui(f: impl FnOnce(&AppWindow)) {
    if let Some(ui) = UI.with(|u| u.borrow().as_ref().and_then(|w| w.upgrade())) {
        f(&ui);
    }
}

fn show() {
    let msgs: Vec<AskMsg> = model(|m| {
        m.msgs
            .iter()
            .map(|m| AskMsg {
                id: m.id,
                user: m.user,
                error: m.error,
                text: m.text.as_str().into(),
                lines: ModelRc::new(VecModel::from(
                    m.lines.iter().map(|l| AskLine { text: l.text.as_str().into(), icon: icons::path(l.icon).into(), state: l.state as i32 }).collect::<Vec<_>>(),
                )),
                offer: match &m.offer {
                    None => "",
                    Some(Offer::Run(_)) => "Go ahead",
                    Some(Offer::Button(_)) => "Add to deck",
                    Some(Offer::Page(..)) => "Add page",
                }
                .into(),
                note: m.note.as_str().into(),
            })
            .collect()
    });
    with_ui(|ui| ui.global::<AskState>().set_msgs(ModelRc::new(VecModel::from(msgs))));
}

fn status(text: &str) {
    with_ui(|ui| ui.global::<AskState>().set_status(text.into()));
}

fn push(user: bool, error: bool, text: String) -> i32 {
    model(|m| {
        m.next_id += 1;
        m.msgs.push(Msg { id: m.next_id, user, error, text, lines: Vec::new(), offer: None, note: String::new() });
        let extra = m.msgs.len().saturating_sub(KEPT);
        m.msgs.drain(..extra);
        m.next_id
    })
}

fn message<R>(id: i32, f: impl FnOnce(&mut Msg) -> R) -> Option<R> {
    model(|m| m.msgs.iter_mut().find(|m| m.id == id).map(f))
}

// ---------------------------------------------------------------- asking

/// The actions on offer, with the ones that take a value written as a pattern.
fn actions(w: &World) -> Vec<Value> {
    let ready = step::GROUPS
        .iter()
        .flat_map(|g| step::catalogue(g, w))
        .filter(|s| !matches!(s, Step::Timer(_) | Step::Wait(_) | Step::MusicVolume(_) | Step::PcVolume(_) | Step::PcVolumeBy(_)))
        .map(|s| {
            let what = match &s {
                Step::App(_) => "open this app on the PC: ",
                Step::Playlist(_) => "play this Spotify playlist: ",
                Step::Command(_) => "run this command on the PC: ",
                Step::Open(_) => "show this page on the tablet: ",
                Step::Light { set: step::Set::Toggle, .. } => "toggle the light ",
                _ => "",
            };
            json!({ "key": s.key(), "label": format!("{what}{}", s.label(w)) })
        });
    let patterns = [
        ("timer:<minutes>", "start a timer on the tablet, 1 to 600 minutes; replaces the running one"),
        ("music:volume:<0-100>", "Spotify volume"),
        ("pc:volume:<0-100>", "PC volume"),
        ("pc:volume:<+n or -n>", "PC volume up or down by n"),
        ("url:<https://…>", "open a web page on the PC"),
        ("wait:<seconds>", "pause between steps, 1 to 120"),
    ];
    ready.chain(patterns.map(|(k, l)| json!({ "key": k, "label": l }))).collect()
}

/// Earlier turns, with what came of them, so "do that again" and "why not?" make sense.
fn conversation() -> Vec<Value> {
    model(|m| {
        let from = m.msgs.len().saturating_sub(REMEMBERED);
        m.msgs[from..]
            .iter()
            .map(|m| {
                let mut text = m.text.clone();
                for l in &m.lines {
                    text += &format!("\n[{}: {}]", match l.state { State::Waiting => "not done yet", State::Done => "done", State::Failed => "failed" }, l.text);
                }
                if !m.note.is_empty() {
                    text += &format!("\n[{}]", m.note);
                }
                json!({ "user": m.user, "text": text })
            })
            .collect()
    })
}

fn send(text: &str) {
    let text = text.trim();
    if text.is_empty() || model(|m| m.busy) {
        return;
    }
    push(true, false, text.chars().take(2000).collect());
    let generation = model(|m| {
        m.busy = true;
        m.generation
    });
    show();
    with_ui(|ui| {
        let st = ui.global::<AskState>();
        st.set_busy(true);
        st.set_status("Thinking…".into());
        let w = deck::world(ui);
        let mut body = json!({
            "op": "ask", "messages": conversation(), "state": w.describe(ui), "actions": [],
            "icons": icons::ICONS.iter().map(|i| i.0).collect::<Vec<_>>(),
        });
        std::thread::spawn(move || {
            // The first request also brings the PC's apps and commands: list them after connecting.
            let r = (if link::hello().is_none() { link::request(json!({ "op": "hello" }), Duration::from_secs(20)).map(drop) } else { Ok(()) })
                .and_then(|()| {
                    body["actions"] = deck::on_ui(|ui| actions(&deck::world(ui))).unwrap_or_default().into();
                    link::request(body, Duration::from_secs(100))
                });
            let _ = slint::invoke_from_event_loop(move || {
                if model(|m| m.generation) == generation {
                    idle();
                    answered(r);
                }
            });
        });
    });
}

fn idle() {
    model(|m| m.busy = false);
    with_ui(|ui| {
        let st = ui.global::<AskState>();
        st.set_busy(false);
        st.set_status(SharedString::new());
    });
}

/// Steps from the assistant's keys; the ones that don't exist here are returned as text.
fn checked(keys: &Value, w: &World) -> (Vec<Step>, Vec<String>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    for key in keys.as_array().into_iter().flatten().filter_map(Value::as_str) {
        match Step::parse(key).filter(|s| s.known(w)) {
            Some(s) if good.len() < 10 => good.push(s),
            Some(_) => {}
            None => bad.push(key.chars().take(60).collect()),
        }
    }
    (good, bad)
}

fn button(v: &Value, w: &World) -> Option<Button> {
    let (steps, _) = checked(&v["steps"], w);
    let name: String = v["name"].as_str().unwrap_or("").trim().chars().take(24).collect();
    let icon = v["icon"].as_str().filter(|i| icons::ICONS.iter().any(|x| x.0 == *i)).unwrap_or("bolt");
    // The deck holds eight steps a button.
    (!steps.is_empty() && !name.is_empty()).then(|| Button { name, icon: icon.into(), steps: steps.iter().take(8).map(Step::key).collect() })
}

/// A step that only runs after a tap when the assistant proposes it.
fn needs_tap(s: &Step) -> bool {
    s.disruptive() || matches!(s, Step::Command(_))
}

fn answered(r: Result<Value, String>) {
    let v = match r {
        Ok(v) => v,
        Err(e) => {
            push(false, true, e);
            return show();
        }
    };
    let mut w = World::default();
    with_ui(|ui| w = deck::world(ui));
    let id = push(false, false, v["reply"].as_str().unwrap_or("").trim().into());
    let (steps, unknown) = checked(&v["run"], &w);
    let page: Vec<Button> = v["page"]["buttons"].as_array().into_iter().flatten().filter_map(|b| button(b, &w)).take(deck::SLOTS).collect();
    let line = |s: &Step| Line { text: s.label(&w), icon: s.icon(), state: State::Waiting };
    let start = message(id, |m| {
        if !steps.is_empty() {
            m.lines = steps.iter().map(line).collect();
            if steps.iter().any(needs_tap) {
                m.offer = Some(Offer::Run(steps));
                return None;
            }
            return Some(steps);
        }
        if !page.is_empty() {
            let name: String = v["page"]["name"].as_str().unwrap_or("New page").chars().take(16).collect();
            m.lines = page.iter().map(|b| Line { text: b.name.clone(), icon: icon_name(&b.icon), state: State::Waiting }).collect();
            m.offer = Some(Offer::Page(name, page));
        } else if let Some(b) = button(&v["button"], &w) {
            m.lines = b.steps().iter().map(line).collect();
            m.note = format!("Button “{}”", b.name);
            m.offer = Some(Offer::Button(b));
        }
        None
    })
    .flatten();
    message(id, |m| m.lines.extend(unknown.into_iter().map(|k| Line { text: format!("{k} doesn't exist here"), icon: "bolt", state: State::Failed })));
    show();
    if let Some(steps) = start {
        carry_out(id, steps);
    }
}

fn icon_name(name: &str) -> &'static str {
    icons::ICONS.iter().find(|i| i.0 == name).map_or("bolt", |i| i.0)
}

fn carry_out(id: i32, steps: Vec<Step>) {
    run::start(
        steps,
        |_| {},
        move |results| {
            message(id, |m| {
                for (l, r) in m.lines.iter_mut().zip(results) {
                    match r {
                        Ok(said) => {
                            l.state = State::Done;
                            if let Some(s) = said {
                                l.text += &format!(": {s}");
                            }
                        }
                        Err(e) => {
                            l.state = State::Failed;
                            l.text += &format!(": {e}");
                        }
                    }
                }
            });
            show();
        },
    );
}

/// The user tapped the offer's button, or turned it down.
fn decide(id: i32, yes: bool) {
    let Some(offer) = message(id, |m| m.offer.take()).flatten() else { return };
    let mut run = None;
    let note = match offer {
        _ if !yes => "Cancelled".into(),
        Offer::Run(steps) => {
            run = Some(steps);
            String::new()
        }
        Offer::Button(b) => {
            let name = b.name.clone();
            deck::add_button(b).map_or_else(|e| e, |page| format!("“{name}” is on {page}"))
        }
        Offer::Page(name, buttons) => deck::add_whole_page(name, buttons).map_or_else(|e| e, |page| format!("Added the page {page}")),
    };
    message(id, |m| m.note = note);
    show();
    if let Some(steps) = run {
        carry_out(id, steps);
    }
}

// ---------------------------------------------------------------- voice

fn microphone() {
    // A second tap ends the recording.
    if let Some(stop) = model(|m| m.stop.clone()) {
        return stop.store(true, Ordering::Relaxed);
    }
    if model(|m| m.busy) {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let generation = model(|m| {
        m.busy = true;
        m.stop = Some(stop.clone());
        m.generation
    });
    with_ui(|ui| {
        let st = ui.global::<AskState>();
        st.set_listening(true);
        st.set_busy(true);
        st.set_status("Listening…".into());
    });
    // Connect and load the speech model meanwhile, so the words don't have to wait for it.
    std::thread::spawn(|| link::request(json!({ "op": "listen" }), Duration::from_secs(60)));
    std::thread::spawn(move || {
        let sound = voice::record(stop, |level| {
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.global::<AskState>().set_level(level)));
        });
        let _ = slint::invoke_from_event_loop(move || {
            model(|m| m.stop = None);
            with_ui(|ui| ui.global::<AskState>().set_listening(false));
            if model(|m| m.generation) == generation {
                status("Writing it down…");
            }
        });
        let text = sound.and_then(|pcm| {
            let audio = base64::engine::general_purpose::STANDARD.encode(pcm);
            link::request(json!({ "op": "transcribe", "audio": audio }), Duration::from_secs(60))
        });
        let _ = slint::invoke_from_event_loop(move || {
            if model(|m| m.generation) != generation {
                return;
            }
            idle();
            match text.map(|v| v["text"].as_str().unwrap_or("").trim().to_string()) {
                Ok(t) if t.is_empty() => {
                    push(false, true, "I didn't hear anything. Tap the microphone and try again.".into());
                    show();
                }
                Ok(t) => send(&t),
                Err(e) => {
                    push(false, true, e);
                    show();
                }
            }
        });
    });
}

fn stop_listening() {
    if let Some(stop) = model(|m| m.stop.clone()) {
        stop.store(true, Ordering::Relaxed);
    }
}

fn clear() {
    stop_listening();
    model(|m| {
        m.generation += 1;
        m.msgs.clear();
    });
    idle();
    show();
}

pub fn init(ui: &AppWindow, screen: &Rc<ScreenPower>) {
    UI.with(|u| *u.borrow_mut() = Some(ui.as_weak()));
    let st = ui.global::<AskState>();
    st.on_send(|t| send(&t));
    st.on_microphone(microphone);
    st.on_clear(clear);
    st.on_decide(decide);
    // Never keep the microphone open behind a dark screen.
    screen.on_change(|on| if !on { stop_listening() });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> World {
        World { apps: vec![("firefox".into(), "Firefox".into())], commands: vec!["Run tests".into()], ..Default::default() }
    }

    #[test]
    fn only_real_actions_get_through() {
        let (good, bad) = checked(&json!(["app:firefox", "app:evil", "timer:25", "pc:shell:rm", 7, "url:file:///etc/passwd"]), &w());
        assert_eq!(good, [Step::App("firefox".into()), Step::Timer(25)]);
        assert_eq!(bad, ["app:evil", "pc:shell:rm", "url:file:///etc/passwd"]);
        assert_eq!(checked(&Value::Null, &w()), (vec![], vec![]));
    }

    #[test]
    fn sleep_and_commands_wait_for_a_tap() {
        for (key, tap) in [("sleep:desk", true), ("command:Run tests", true), ("wake:desk", false), ("music:pause", false)] {
            assert_eq!(needs_tap(&Step::parse(key).unwrap()), tap, "{key}");
        }
    }

    #[test]
    fn proposed_buttons_are_cleaned() {
        let b = button(&json!({ "name": " Study ", "icon": "nope", "steps": ["timer:45", "app:evil"] }), &w()).unwrap();
        assert_eq!((b.name.as_str(), b.icon.as_str(), b.steps), ("Study", "bolt", vec!["timer:45".to_string()]));
        assert!(button(&json!({ "name": "x", "icon": "bolt", "steps": ["app:evil"] }), &w()).is_none());
    }
}
