//! What the other modules know right now, gathered on the UI thread: the Deck's buttons
//! show it and the assistant answers from it.

use super::link;
use crate::modules::{smarthome, t3};
use crate::{AppState, AppWindow, SpotifyState};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

#[derive(Clone, Default)]
pub struct World {
    pub lights: Vec<smarthome::Light>,
    pub devices: Vec<smarthome::Device>,
    /// (name, uri)
    pub playlists: Vec<(String, String)>,
    pub playing: bool,
    pub song: String,
    pub artist: String,
    pub player: String,
    pub music_volume: u8,
    pub pc_name: String,
    /// The PC answered its last question.
    pub pc_online: bool,
    pub pc: Value,
    /// (desktop entry, name)
    pub apps: Vec<(String, String)>,
    pub commands: Vec<String>,
    pub agents: Option<Vec<t3::Agent>>,
    /// (seconds left, minutes set)
    pub timer: Option<(u64, u16)>,
}

impl World {
    pub fn light(&self, device: &str, dp: &str) -> Option<&smarthome::Light> {
        self.lights.iter().find(|l| l.device == device && l.dp == dp)
    }

    pub fn device(&self, name: &str) -> Option<&smarthome::Device> {
        self.devices.iter().find(|d| d.name == name)
    }

    pub fn now(ui: &AppWindow, pc: Option<&Value>, timer: Option<(u64, u16)>) -> Self {
        let sp = ui.global::<SpotifyState>();
        let hello = link::hello().unwrap_or(Value::Null);
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        Self {
            lights: smarthome::lights(),
            devices: smarthome::devices(),
            playlists: sp.get_playlists().iter().map(|t| (t.name.to_string(), t.uri.to_string())).collect(),
            playing: sp.get_playing(),
            song: sp.get_song_title().into(),
            artist: sp.get_artist().into(),
            player: sp.get_device_name().into(),
            music_volume: (sp.get_volume() * 100.0).round() as u8,
            pc_name: super::pc_name(),
            pc_online: pc.is_some(),
            pc: pc.cloned().unwrap_or(Value::Null),
            apps: hello["apps"].as_array().into_iter().flatten().map(|a| (text(&a["id"]), text(&a["name"]))).collect(),
            commands: hello["commands"].as_array().into_iter().flatten().map(text).collect(),
            agents: t3::agents(),
            timer,
        }
    }

    /// For the assistant. Names and states only: no addresses, ids or keys.
    pub fn describe(&self, ui: &AppWindow) -> Value {
        let app = ui.global::<AppState>();
        json!({
            "time": format!("{} {} {}", app.get_date(), app.get_clock(), app.get_ampm()).trim(),
            "tablet": { "battery": app.get_battery(), "charging": app.get_charging() },
            "lights": self.lights.iter().map(|l| json!({ "name": l.name, "state": if !l.online { "not reachable" } else if l.on { "on" } else { "off" } })).collect::<Vec<_>>(),
            "devices": self.devices.iter().map(|d| json!({ "name": d.name, "online": d.online })).collect::<Vec<_>>(),
            "music": { "playing": self.playing, "song": self.song, "artist": self.artist, "device": self.player, "volume": self.music_volume },
            "pc": { "name": self.pc_name, "connected": self.pc_online, "state": self.pc },
            "coding agents in T3 Code": match &self.agents {
                None => json!("not connected"),
                Some(a) => a.iter().map(|a| json!({ "project": a.project, "task": a.title, "state": if a.waiting { "waiting for the user's answer" } else { "working" } })).collect(),
            },
            "timer": self.timer.map(|(left, total)| json!({ "minutes": total, "seconds left": left })),
        })
    }
}
