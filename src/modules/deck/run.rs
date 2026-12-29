//! Carries out steps, one after the other, on a thread of its own.

use super::step::Step;
use super::{link, on_ui};
use crate::AppState;
use crate::modules::{smarthome, spotify, terminal};
use serde_json::{Value, json};
use slint::ComponentHandle;
use std::time::{Duration, Instant};

const PC_WAKES_IN: Duration = Duration::from_secs(90);

pub type Outcome = Result<Option<String>, String>;

/// Runs `steps`; `progress(i)` before each one and `done` at the end are called on the UI
/// thread. A failed step doesn't hold up the others: each is reported by itself.
pub fn start(steps: Vec<Step>, progress: impl Fn(usize) + Send + Clone + 'static, done: impl FnOnce(Vec<Outcome>) + Send + 'static) {
    std::thread::spawn(move || {
        let mut woke = false;
        let results = steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let progress = progress.clone();
                on_ui(move |_| progress(i));
                let r = exec(s, woke);
                woke |= matches!(s, Step::Wake(_)) && r.is_ok();
                eprintln!("deck: {} {}", s.key().split(':').take(2).collect::<Vec<_>>().join(":"), r.as_ref().err().map_or("ok", String::as_str));
                r
            })
            .collect();
        on_ui(move |_| done(results));
    });
}

fn pc(body: Value, limit: u64, woke: bool) -> Outcome {
    let limit = Duration::from_secs(limit);
    let v = if woke { link::request_when_awake(body, limit, PC_WAKES_IN)? } else { link::request(body, limit)? };
    if v.get("cpu").is_some() {
        let v = v.clone();
        on_ui(move |_| super::pc_answered(Ok(v)));
    }
    Ok(v["message"].as_str().filter(|m| !m.is_empty()).map(str::to_string))
}

fn music(what: spotify::Music) -> Outcome {
    let (before, _) = spotify::finished();
    if !on_ui(move |ui| spotify::command(ui, what)).ok_or("The app is closing")?? {
        return Ok(None);
    }
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        let (count, error) = spotify::finished();
        if count > before {
            return error.map_or(Ok(None), Err);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    Err("Spotify didn't answer".into())
}

fn light(device: &str, dp: &str, set: super::step::Set) -> Outcome {
    let look = |device: &str, dp: &str| {
        let (d, p) = (device.to_string(), dp.to_string());
        on_ui(move |_| smarthome::lights().into_iter().find(|l| l.device == d && l.dp == p)).flatten().ok_or("That light isn't set up any more".to_string())
    };
    let now = look(device, dp)?;
    if !now.online {
        return Err(format!("{} isn't connected", now.name));
    }
    let want = set.target(now.on);
    if now.on == want && !now.pending {
        return Ok(None);
    }
    let (d, p) = (device.to_string(), dp.to_string());
    on_ui(move |_| smarthome::set_light(&d, &p, want));
    let until = Instant::now() + Duration::from_secs(7);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
        let l = look(device, dp)?;
        if !l.pending && l.on == want {
            return Ok(None);
        }
        if !l.online {
            return Err(format!("{} lost its connection", l.name));
        }
    }
    Err(format!("No answer from {}", now.name))
}

fn device(name: &str, action: smarthome::DeviceAction) -> Outcome {
    let name = name.to_string();
    on_ui(move |_| smarthome::device_job(&name, action)).ok_or("The app is closing")??().map(|()| None)
}

fn exec(step: &Step, woke: bool) -> Outcome {
    use spotify::Music;
    match step {
        Step::Light { device, dp, set } => light(device, dp, *set),
        Step::Play => music(Music::Play),
        Step::Pause => music(Music::Pause),
        Step::PlayPause => music(Music::Toggle),
        Step::Next => music(Music::Next),
        Step::Previous => music(Music::Previous),
        Step::MusicVolume(v) => music(Music::Volume(*v as f32 / 100.0)),
        Step::Playlist(uri) => music(Music::Playlist(uri.clone())),
        Step::Mic(s) => pc(json!({ "op": "mic", "set": s.key() }), 10, woke),
        Step::Mute(s) => pc(json!({ "op": "mute", "set": s.key() }), 10, woke),
        Step::PcVolume(v) => pc(json!({ "op": "volume", "value": v }), 10, woke),
        Step::PcVolumeBy(v) => pc(json!({ "op": "volume", "by": v }), 10, woke),
        Step::PcStats => {
            pc(json!({ "op": "stats" }), 10, woke)?;
            Ok(on_ui(|ui| super::pc_summary(&super::world(ui))))
        }
        Step::Lock => pc(json!({ "op": "lock" }), 10, woke),
        Step::App(a) => pc(json!({ "op": "app", "app": a }), 20, woke),
        Step::Url(u) => pc(json!({ "op": "url", "url": u }), 20, woke),
        Step::Command(c) => pc(json!({ "op": "command", "name": c }), 910, woke),
        Step::Sleep(d) => device(d, smarthome::DeviceAction::Sleep),
        Step::Wake(d) => device(d, smarthome::DeviceAction::Wake),
        Step::SpotifyOn(d) => device(d, smarthome::DeviceAction::Spotify),
        Step::Ssh(d) => {
            let d = d.clone();
            on_ui(move |ui| {
                terminal::run_command(&format!("ssh {}", smarthome::ssh_host(&d)?));
                ui.global::<AppState>().invoke_open("terminal".into());
                Ok(None)
            })
            .ok_or("The app is closing")?
        }
        Step::Open(page) => {
            let page = page.clone();
            on_ui(move |ui| ui.global::<AppState>().invoke_open(page.into()));
            Ok(None)
        }
        Step::ScreenOff => {
            on_ui(|ui| ui.global::<AppState>().invoke_screen_off());
            Ok(None)
        }
        Step::Timer(m) => {
            let m = *m;
            on_ui(move |_| super::set_timer(Some(m)));
            Ok(None)
        }
        Step::TimerStop => {
            on_ui(|_| super::set_timer(None));
            Ok(None)
        }
        Step::Wait(s) => {
            std::thread::sleep(Duration::from_secs(*s as u64));
            Ok(None)
        }
    }
}
