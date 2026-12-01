//! Look up lyrics on demand and follow the local Spotify playback clock.

use super::api::{Item, url_encode};
use crate::{AppState, AppWindow, SpotifyState};
use serde::Deserialize;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::time::Duration;

#[derive(Default)]
struct View {
    track: Option<Item>,
    generation: u64,
    requested: bool,
    lines: Vec<(i64, String)>,
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

pub(super) fn init(ui: &AppWindow) {
    let weak = ui.as_weak();
    ui.global::<SpotifyState>().on_open_lyrics(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<SpotifyState>().set_lyrics_open(true);
            request(&ui);
            update_position(&ui);
        }
    });
}

pub(super) fn set_track(ui: &AppWindow, item: Option<&Item>) {
    let item = item.filter(|item| {
        !item.uri.is_empty() && !item.name.is_empty() && item.artists.first().is_some_and(|a| !a.name.is_empty())
    });
    let st = ui.global::<SpotifyState>();
    VIEW.with_borrow_mut(|view| {
        if view.track.as_ref().map(|t| &t.uri) != item.map(|t| &t.uri) {
            *view = View { track: item.cloned(), generation: view.generation + 1, ..View::default() };
            st.set_lyrics_message(if item.is_some() { "Loading lyrics…" } else { "No song playing" }.into());
            st.set_lyrics_text(SharedString::new());
            st.set_lyrics_synced(false);
            st.set_lyrics_lines(ModelRc::default());
            st.set_lyrics_active_line(-1);
        }
    });
    request(ui);
    update_position(ui);
}

fn visible(ui: &AppWindow) -> bool {
    let app = ui.global::<AppState>();
    app.get_current() == "spotify" && !app.get_spotify_focus() && ui.global::<SpotifyState>().get_lyrics_open()
}

fn request(ui: &AppWindow) {
    if !visible(ui) {
        return;
    }
    let pending = VIEW.with_borrow_mut(|view| {
        if view.requested {
            return None;
        }
        let track = view.track.clone()?;
        view.requested = true;
        Some((track, view.generation))
    });
    let Some((track, generation)) = pending else { return };
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = fetch(&track);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let applied = VIEW.with_borrow_mut(|view| {
                if view.generation != generation {
                    return false;
                }
                let st = ui.global::<SpotifyState>();
                match result {
                    Ok(Some(lyrics)) if lyrics.instrumental => st.set_lyrics_message("Instrumental track".into()),
                    Ok(Some(lyrics)) => {
                        view.lines = parse_lrc(lyrics.synced_lyrics.as_deref().unwrap_or_default());
                        let text = lyrics.plain_lyrics.filter(|text| !text.trim().is_empty()).unwrap_or_else(|| {
                            view.lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n")
                        });
                        let lines: Vec<SharedString> = view.lines.iter().map(|(_, line)| line.as_str().into()).collect();
                        st.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
                        st.set_lyrics_synced(!view.lines.is_empty());
                        st.set_lyrics_message(if text.trim().is_empty() { "Lyrics unavailable" } else { "" }.into());
                        st.set_lyrics_text(text.into());
                    }
                    Ok(None) => st.set_lyrics_message("Lyrics unavailable".into()),
                    Err(error) => {
                        eprintln!("spotify lyrics: {error}");
                        st.set_lyrics_message("Couldn’t load lyrics".into());
                    }
                }
                true
            });
            if applied {
                update_position(&ui);
            }
        });
    });
}

pub(super) fn update_position(ui: &AppWindow) {
    if !visible(ui) {
        return;
    }
    let st = ui.global::<SpotifyState>();
    VIEW.with_borrow(|view| {
        if view.lines.is_empty() {
            return;
        }
        // The first timestamp may be after a long intro. Show it as upcoming.
        let next = view.lines.partition_point(|(ms, _)| *ms <= i64::from(st.get_position_ms()));
        let active = next as i32 - 1;
        if st.get_lyrics_active_line() != active {
            st.set_lyrics_active_line(active);
        }
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lyrics {
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

fn fetch(track: &Item) -> Result<Option<Lyrics>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut url = format!(
        "https://lrclib.net/api/get?track_name={}&artist_name={}",
        url_encode(&track.name),
        url_encode(&track.artists[0].name)
    );
    if let Some(album) = track.album.as_ref().filter(|album| !album.name.is_empty()) {
        url.push_str(&format!("&album_name={}", url_encode(&album.name)));
    }
    let seconds = (track.duration_ms as f64 / 1000.0).round() as i64;
    if (1..=3600).contains(&seconds) {
        url.push_str(&format!("&duration={seconds}"));
    }
    let mut response = agent.get(&url)
        .header("User-Agent", concat!("DebianTabletAssistant/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|error| error.to_string())?;
    match response.status().as_u16() {
        200 => response.body_mut().with_config().limit(512 * 1024).read_json().map(Some).map_err(|error| error.to_string()),
        404 => Ok(None),
        status => Err(format!("LRCLIB returned HTTP {status}")),
    }
}

fn parse_lrc(text: &str) -> Vec<(i64, String)> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_start();
        let start = lines.len();
        while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            let Some(ms) = timestamp_ms(tag) else { break };
            lines.push((ms, String::new()));
            rest = tail;
        }
        for (_, line) in &mut lines[start..] {
            line.push_str(rest.trim());
        }
    }
    lines.sort_by_key(|(ms, _)| *ms);
    lines
}

fn timestamp_ms(tag: &str) -> Option<i64> {
    let (minutes, seconds) = tag.split_once(':')?;
    let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let minutes: i64 = minutes.parse().ok()?;
    let seconds: i64 = seconds.parse().ok()?;
    if minutes < 0 || !(0..60).contains(&seconds) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let fraction = &fraction[..fraction.len().min(3)];
    let millis = fraction.parse::<i64>().unwrap_or(0) * 10_i64.pow(3 - fraction.len() as u32);
    minutes.checked_mul(60_000)?.checked_add(seconds * 1000 + millis)
}
