//! One thing Sloppy OS can do, written as a short key such as `music:pause` or `timer:25`.
//! Deck buttons are lists of these keys, and they are the only thing the assistant can ask for.

use super::world::World;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Set {
    On,
    Off,
    Toggle,
}

impl Set {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "on" => Set::On,
            "off" => Set::Off,
            "toggle" => Set::Toggle,
            _ => return None,
        })
    }
    pub fn key(self) -> &'static str {
        match self {
            Set::On => "on",
            Set::Off => "off",
            Set::Toggle => "toggle",
        }
    }
    /// The state this leads to from `now`.
    pub fn target(self, now: bool) -> bool {
        match self {
            Set::On => true,
            Set::Off => false,
            Set::Toggle => !now,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Step {
    Light { device: String, dp: String, set: Set },
    Play,
    Pause,
    PlayPause,
    Next,
    Previous,
    MusicVolume(u8),
    Playlist(String),
    /// Microphone of the PC; on = live.
    Mic(Set),
    /// Sound of the PC; on = muted.
    Mute(Set),
    PcVolume(u8),
    PcVolumeBy(i8),
    PcStats,
    Lock,
    App(String),
    Url(String),
    Command(String),
    Sleep(String),
    Wake(String),
    SpotifyOn(String),
    /// A shell on that device, in the Terminal.
    Ssh(String),
    Open(String),
    ScreenOff,
    Timer(u16),
    TimerStop,
    Wait(u8),
}

/// Pages a button can open: id, name, icon.
pub const PAGES: &[(&str, &str, &str)] = &[
    ("t3", "T3 Code", "code"),
    ("terminal", "Terminal", "terminal"),
    ("spotify", "Spotify", "music"),
    ("news", "News", "book"),
    ("space", "Space", "globe"),
    ("stats", "Stats", "chart"),
    ("ask", "Ask Sloppy", "spark"),
    ("home", "Home screen", "grid"),
    ("settings", "Settings", "tune"),
];

impl Step {
    pub fn parse(key: &str) -> Option<Self> {
        let (kind, rest) = key.trim().split_once(':').unwrap_or((key.trim(), ""));
        let text = || (!rest.is_empty()).then(|| rest.to_string());
        let percent = |s: &str| s.parse::<u8>().ok().filter(|v| *v <= 100);
        Some(match kind {
            "light" => {
                let mut p = rest.rsplitn(3, ':');
                let (set, dp, device) = (Set::parse(p.next()?)?, p.next()?.to_string(), p.next()?.to_string());
                Step::Light { device, dp, set }
            }
            "music" => match rest.split_once(':').unwrap_or((rest, "")) {
                ("play", "") => Step::Play,
                ("pause", "") => Step::Pause,
                ("toggle", "") => Step::PlayPause,
                ("next", "") => Step::Next,
                ("previous", "") => Step::Previous,
                ("volume", v) => Step::MusicVolume(percent(v)?),
                _ => return None,
            },
            "playlist" => Step::Playlist(text()?),
            "pc" => match rest.split_once(':').unwrap_or((rest, "")) {
                ("mic", s) => Step::Mic(Set::parse(s)?),
                ("mute", s) => Step::Mute(Set::parse(s)?),
                ("volume", v) if v.starts_with(['+', '-']) => Step::PcVolumeBy(v.parse().ok().filter(|v| (-100..=100).contains(v))?),
                ("volume", v) => Step::PcVolume(percent(v)?),
                ("stats", "") => Step::PcStats,
                ("lock", "") => Step::Lock,
                _ => return None,
            },
            "app" => Step::App(text()?),
            "url" => Step::Url(text().filter(|u| (u.starts_with("https://") || u.starts_with("http://")) && !u.contains(char::is_whitespace))?),
            "command" => Step::Command(text()?),
            "sleep" => Step::Sleep(text()?),
            "wake" => Step::Wake(text()?),
            "spotify-on" => Step::SpotifyOn(text()?),
            "ssh" => Step::Ssh(text()?),
            "open" => Step::Open(PAGES.iter().find(|p| p.0 == rest)?.0.into()),
            "screen" if rest == "off" => Step::ScreenOff,
            "timer" if rest == "stop" => Step::TimerStop,
            "timer" => Step::Timer(rest.parse().ok().filter(|m| (1..=600).contains(m))?),
            "wait" => Step::Wait(rest.parse().ok().filter(|s| (1..=120).contains(s))?),
            _ => return None,
        })
    }

    pub fn key(&self) -> String {
        match self {
            Step::Light { device, dp, set } => format!("light:{device}:{dp}:{}", set.key()),
            Step::Play => "music:play".into(),
            Step::Pause => "music:pause".into(),
            Step::PlayPause => "music:toggle".into(),
            Step::Next => "music:next".into(),
            Step::Previous => "music:previous".into(),
            Step::MusicVolume(v) => format!("music:volume:{v}"),
            Step::Playlist(u) => format!("playlist:{u}"),
            Step::Mic(s) => format!("pc:mic:{}", s.key()),
            Step::Mute(s) => format!("pc:mute:{}", s.key()),
            Step::PcVolume(v) => format!("pc:volume:{v}"),
            Step::PcVolumeBy(v) => format!("pc:volume:{v:+}"),
            Step::PcStats => "pc:stats".into(),
            Step::Lock => "pc:lock".into(),
            Step::App(a) => format!("app:{a}"),
            Step::Url(u) => format!("url:{u}"),
            Step::Command(c) => format!("command:{c}"),
            Step::Sleep(d) => format!("sleep:{d}"),
            Step::Wake(d) => format!("wake:{d}"),
            Step::SpotifyOn(d) => format!("spotify-on:{d}"),
            Step::Ssh(d) => format!("ssh:{d}"),
            Step::Open(p) => format!("open:{p}"),
            Step::ScreenOff => "screen:off".into(),
            Step::Timer(m) => format!("timer:{m}"),
            Step::TimerStop => "timer:stop".into(),
            Step::Wait(s) => format!("wait:{s}"),
        }
    }

    /// Short name for a button or a list row.
    pub fn label(&self, w: &World) -> String {
        match self {
            Step::Light { device, dp, set } => {
                let name = w.light(device, dp).map_or("Light", |l| l.name.as_str());
                match set {
                    Set::Toggle => name.into(),
                    s => format!("{name} {}", s.key()),
                }
            }
            Step::Play => "Play music".into(),
            Step::Pause => "Pause music".into(),
            Step::PlayPause => "Play / pause".into(),
            Step::Next => "Next song".into(),
            Step::Previous => "Previous song".into(),
            Step::MusicVolume(v) => format!("Music at {v}%"),
            Step::Playlist(u) => w.playlists.iter().find(|p| p.1 == *u).map_or("Playlist".into(), |p| p.0.clone()),
            Step::Mic(Set::Toggle) => "Mic".into(),
            Step::Mic(Set::On) => "Unmute mic".into(),
            Step::Mic(Set::Off) => "Mute mic".into(),
            Step::Mute(Set::Toggle) => "PC sound".into(),
            Step::Mute(Set::On) => "Mute PC".into(),
            Step::Mute(Set::Off) => "Unmute PC".into(),
            Step::PcVolume(v) => format!("PC volume {v}%"),
            Step::PcVolumeBy(v) => format!("PC volume {v:+}%"),
            Step::PcStats => "PC stats".into(),
            Step::Lock => "Lock PC".into(),
            Step::App(a) => w.apps.iter().find(|x| x.0 == *a).map_or(a.clone(), |x| x.1.clone()),
            Step::Url(u) => u.split_once("://").map_or(u.as_str(), |x| x.1).trim_start_matches("www.").trim_end_matches('/').chars().take(40).collect(),
            Step::Command(c) => c.clone(),
            Step::Sleep(d) => format!("Sleep {d}"),
            Step::Wake(d) => format!("Wake {d}"),
            Step::SpotifyOn(d) => format!("Spotify on {d}"),
            Step::Ssh(d) => format!("SSH to {d}"),
            Step::Open(p) => PAGES.iter().find(|x| x.0 == p).map_or(p.clone(), |x| x.1.into()),
            Step::ScreenOff => "Screen off".into(),
            Step::Timer(m) => format!("{m} min timer"),
            Step::TimerStop => "Stop timer".into(),
            Step::Wait(s) => format!("Wait {s} s"),
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Step::Light { .. } => "bulb",
            Step::Play | Step::PlayPause => "play",
            Step::Pause => "pause",
            Step::Next => "next",
            Step::Previous => "previous",
            Step::Playlist(_) | Step::SpotifyOn(_) => "music",
            Step::MusicVolume(_) | Step::Mute(_) | Step::PcVolume(_) | Step::PcVolumeBy(_) => "volume",
            Step::Mic(_) => "mic",
            Step::PcStats => "chart",
            Step::Lock => "lock",
            Step::App(_) => "app",
            Step::Url(_) => "globe",
            Step::Command(_) | Step::Ssh(_) => "terminal",
            Step::Sleep(_) => "moon",
            Step::Wake(_) => "power",
            Step::Open(p) => PAGES.iter().find(|x| x.0 == p).map_or("grid", |x| x.2),
            Step::ScreenOff => "screen",
            Step::Timer(_) | Step::TimerStop | Step::Wait(_) => "clock",
        }
    }

    /// Needs the PC's Sloppy Link.
    pub fn needs_pc(&self) -> bool {
        matches!(self, Step::Mic(_) | Step::Mute(_) | Step::PcVolume(_) | Step::PcVolumeBy(_) | Step::PcStats | Step::Lock | Step::App(_) | Step::Url(_) | Step::Command(_))
    }

    /// Asks first, whoever started it: it can interrupt work.
    pub fn disruptive(&self) -> bool {
        matches!(self, Step::Sleep(_))
    }

    /// Whether this exists here right now. The assistant's answers are checked with it.
    pub fn known(&self, w: &World) -> bool {
        match self {
            Step::Light { device, dp, .. } => w.light(device, dp).is_some(),
            Step::Playlist(u) => w.playlists.iter().any(|p| p.1 == *u),
            Step::App(a) => w.apps.iter().any(|x| x.0 == *a),
            Step::Command(c) => w.commands.contains(c),
            Step::Sleep(d) | Step::Wake(d) => w.devices.iter().any(|x| x.name == *d && x.power),
            Step::SpotifyOn(d) => w.devices.iter().any(|x| x.name == *d && x.spotify),
            Step::Ssh(d) => w.devices.iter().any(|x| x.name == *d && x.ssh),
            _ => true,
        }
    }
}

/// The picker's tabs.
pub const GROUPS: &[&str] = &["Lights", "Music", "PC", "Apps", "Devices", "Tablet", "Timer"];

/// Every ready-made action in one of `GROUPS`.
pub fn catalogue(group: &str, w: &World) -> Vec<Step> {
    let all = [Set::Toggle, Set::On, Set::Off];
    match group {
        "Lights" => w.lights.iter().flat_map(|l| all.map(|set| Step::Light { device: l.device.clone(), dp: l.dp.clone(), set })).collect(),
        "Music" => [Step::PlayPause, Step::Play, Step::Pause, Step::Next, Step::Previous]
            .into_iter()
            .chain([20, 40, 60, 80].map(Step::MusicVolume))
            .chain(w.playlists.iter().map(|p| Step::Playlist(p.1.clone())))
            .collect(),
        "PC" => all
            .map(Step::Mic)
            .into_iter()
            .chain(all.map(Step::Mute))
            .chain([Step::PcVolumeBy(10), Step::PcVolumeBy(-10), Step::PcVolume(30), Step::PcVolume(60), Step::PcStats, Step::Lock])
            .chain(w.commands.iter().cloned().map(Step::Command))
            .collect(),
        "Apps" => w.apps.iter().map(|a| Step::App(a.0.clone())).collect(),
        "Devices" => w
            .devices
            .iter()
            .flat_map(|d| {
                let power = d.power.then(|| [Step::Sleep(d.name.clone()), Step::Wake(d.name.clone())]);
                power.into_iter().flatten().chain(d.spotify.then(|| Step::SpotifyOn(d.name.clone()))).chain(d.ssh.then(|| Step::Ssh(d.name.clone())))
            })
            .collect(),
        "Tablet" => PAGES.iter().map(|p| Step::Open(p.0.into())).chain([Step::ScreenOff]).collect(),
        "Timer" => [5, 10, 15, 25, 45, 60, 90].map(Step::Timer).into_iter().chain([Step::TimerStop]).chain([2, 5, 10, 30].map(Step::Wait)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_survive_a_round_trip() {
        for key in [
            "light:bf12:1:toggle", "music:play", "music:volume:40", "playlist:spotify:playlist:abc", "pc:mic:off", "pc:mute:on", "pc:volume:30",
            "pc:volume:+10", "pc:volume:-10", "pc:lock", "app:org.gnome.Calculator", "url:https://example.org/a:b", "command:Run tests: all", "sleep:desk", "ssh:desk",
            "open:t3", "screen:off", "timer:25", "timer:stop", "wait:5",
        ] {
            assert_eq!(Step::parse(key).unwrap_or_else(|| panic!("{key}")).key(), key);
        }
    }

    #[test]
    fn nonsense_is_refused() {
        for key in [
            "", "light", "light:x:on", "light:x:1:maybe", "music:volume:101", "music:volume:", "music:play:x", "pc:volume:+200", "pc:shell:ls", "url:file:///etc/passwd",
            "url:javascript:x", "url:https://a b", "open:nowhere", "open:smarthome", "ssh:", "timer:0", "timer:9999", "timer:", "wait:500", "run:rm", "app:", "command:",
        ] {
            assert_eq!(Step::parse(key), None, "{key}");
        }
    }

    #[test]
    fn only_things_that_exist_are_known() {
        let w = World { commands: vec!["Run tests".into()], ..Default::default() };
        assert!(Step::parse("command:Run tests").unwrap().known(&w));
        for key in ["command:Other", "app:firefox", "light:x:1:on", "sleep:desk", "ssh:desk", "playlist:x"] {
            assert!(!Step::parse(key).unwrap().known(&w), "{key}");
        }
    }
}
