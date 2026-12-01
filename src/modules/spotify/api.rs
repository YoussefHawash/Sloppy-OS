//! Spotify Web API client: tokens, player state, playback commands, playlists.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const SCOPES: &str = "user-read-playback-state user-modify-playback-state user-read-currently-playing \
playlist-read-private playlist-read-collaborative user-library-read";
pub const REDIRECT_URI: &str = "http://127.0.0.1:8888/callback";
const API: &str = "https://api.spotify.com/v1";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";
const PLAYLIST_ITEMS_FORBIDDEN: &str =
    "Spotify only shares song lists for playlists you own or collaborate on. Open this playlist in Spotify to browse its songs.";

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    pub client_id: String,
    pub refresh_token: String,
}

/// ~/.config/assistant/spotify.json, or the old spotify-deck location if only that exists.
pub fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("SPOTIFY_DECK_CONFIG") {
        return p.into();
    }
    let new = crate::settings::config_dir().join("spotify.json");
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    let old = PathBuf::from(home).join(".config/spotify-deck/config.json");
    if !new.exists() && old.exists() { old } else { new }
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let path = config_path();
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(tmp, path)
    }
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .http_status_as_error(false)
        .build()
        .into()
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[derive(Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub expires_in: u64,
    pub refresh_token: Option<String>,
}

// ---- API data ---------------------------------------------------------------

#[derive(Deserialize, Default, Clone)]
pub struct ImageRef {
    pub url: String,
    pub width: Option<u32>,
}

#[derive(Deserialize, Default, Clone)]
pub struct Named {
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize, Default, Clone)]
pub struct Album {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub images: Vec<ImageRef>,
}

#[derive(Deserialize, Default, Clone)]
pub struct Item {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub artists: Vec<Named>,
    pub album: Option<Album>,
    /// Podcast episodes have their own images and a show instead of artists.
    #[serde(default)]
    pub images: Vec<ImageRef>,
    pub show: Option<Named>,
}

impl Item {
    pub fn subtitle(&self) -> String {
        if !self.artists.is_empty() {
            self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
        } else {
            self.show.as_ref().map(|s| s.name.clone()).unwrap_or_default()
        }
    }
    pub fn images(&self) -> &[ImageRef] {
        match &self.album {
            Some(a) if !a.images.is_empty() => &a.images,
            _ => &self.images,
        }
    }
}

#[derive(Deserialize, Default, Clone)]
pub struct Device {
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub is_active: bool,
    pub volume_percent: Option<i64>,
    #[serde(default = "yes")]
    pub supports_volume: bool,
}
fn yes() -> bool {
    true
}

/// Actions Spotify won't accept for the current track/device (`true` = disallowed).
#[derive(Deserialize, Default, Clone)]
pub struct Disallows {
    #[serde(default)]
    pub seeking: bool,
    #[serde(default)]
    pub skipping_next: bool,
    #[serde(default)]
    pub skipping_prev: bool,
    #[serde(default)]
    pub toggling_shuffle: bool,
    #[serde(default)]
    pub toggling_repeat_context: bool,
}

#[derive(Deserialize, Default, Clone)]
pub struct Actions {
    #[serde(default)]
    pub disallows: Disallows,
}

#[derive(Deserialize, Default, Clone)]
pub struct PlayerState {
    #[serde(default)]
    pub actions: Actions,
    pub device: Option<Device>,
    #[serde(default)]
    pub shuffle_state: bool,
    #[serde(default)]
    pub repeat_state: String,
    #[serde(default)]
    pub is_playing: bool,
    pub progress_ms: Option<i64>,
    pub item: Option<Item>,
}

#[derive(Deserialize)]
struct Devices {
    devices: Vec<Device>,
}

#[derive(Deserialize, Clone)]
pub struct Playlist {
    pub name: String,
    pub uri: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub images: Vec<ImageRef>,
}

fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<ImageRef>, D::Error> {
    Ok(Option::<Vec<ImageRef>>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct Page<T> {
    items: Vec<Option<T>>,
    next: Option<String>,
}

#[derive(Deserialize)]
struct Me {
    id: String,
}

#[derive(Deserialize)]
struct LibraryPlaylist {
    #[serde(flatten)]
    playlist: Playlist,
    owner: Option<Me>,
}

#[derive(Deserialize)]
struct ApiError {
    error: ApiErrorBody,
}
#[derive(Deserialize)]
struct ApiErrorBody {
    #[serde(default)]
    message: String,
    #[serde(default)]
    reason: String,
}

// ---- Client -----------------------------------------------------------------

pub struct Client {
    agent: ureq::Agent,
    config: Config,
    access_token: String,
    expires_at: Instant,
}

pub type ApiResult<T> = Result<T, String>;

impl Client {
    pub fn new(config: Config) -> Self {
        Self { agent: agent(), config, access_token: String::new(), expires_at: Instant::now() }
    }

    fn token(&mut self) -> ApiResult<String> {
        if Instant::now() + Duration::from_secs(60) < self.expires_at {
            return Ok(self.access_token.clone());
        }
        match self.refresh() {
            Err(e) => {
                // Another process (e.g. a newer login) may have rotated the token on disk.
                match Config::load() {
                    Ok(c) if c.refresh_token != self.config.refresh_token => {
                        eprintln!("spotify: refresh failed ({e}); retrying with the saved login");
                        self.config = c;
                        self.refresh()
                    }
                    _ => Err(e),
                }
            }
            ok => ok,
        }
    }

    fn refresh(&mut self) -> ApiResult<String> {
        let mut resp = self
            .agent
            .post(TOKEN_URL)
            .send_form([
                ("grant_type", "refresh_token"),
                ("refresh_token", self.config.refresh_token.as_str()),
                ("client_id", self.config.client_id.as_str()),
            ])
            .map_err(|e| format!("token refresh: {e}"))?;
        if !resp.status().is_success() {
            let body = resp.body_mut().read_to_string().unwrap_or_default();
            return Err(format!("token refresh failed ({}): {body}", resp.status()));
        }
        let t: TokenResponse = resp.body_mut().read_json().map_err(|e| format!("token json: {e}"))?;
        self.access_token = t.access_token;
        self.expires_at = Instant::now() + Duration::from_secs(t.expires_in);
        // PKCE refresh tokens rotate: persist the new one or the next restart fails.
        if let Some(rt) = t.refresh_token {
            if rt != self.config.refresh_token {
                self.config.refresh_token = rt;
                if let Err(e) = self.config.save_to(&config_path()) {
                    eprintln!("warning: could not save rotated refresh token: {e}");
                }
            }
        }
        Ok(self.access_token.clone())
    }

    fn check(resp: &mut ureq::http::Response<ureq::Body>) -> ApiResult<()> {
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(());
        }
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        let detail = serde_json::from_str::<ApiError>(&body)
            .map(|e| if e.error.reason.is_empty() { e.error.message } else { e.error.reason })
            .unwrap_or(body);
        Err(match (status, detail.as_str()) {
            (404, d) if d.contains("NO_ACTIVE_DEVICE") || d.to_lowercase().contains("no active device") => {
                "NO_ACTIVE_DEVICE".into()
            }
            (403, d) if d.contains("PREMIUM") => "Spotify Premium is required to control playback".into(),
            (403, _) => "Spotify doesn't allow that on this device right now".into(),
            (429, _) => "Rate limited by Spotify, slowing down".into(),
            _ => format!("Spotify error {status}: {detail}"),
        })
    }

    fn get_json<T: serde::de::DeserializeOwned>(&mut self, path: &str) -> ApiResult<Option<T>> {
        let tok = self.token()?;
        let mut resp = self
            .agent
            .get(format!("{API}{path}"))
            .header("Authorization", format!("Bearer {tok}"))
            .call()
            .map_err(|e| format!("network: {e}"))?;
        if resp.status().as_u16() == 204 {
            return Ok(None);
        }
        if resp.status().as_u16() == 403 && path.starts_with("/playlists/") && path.contains("/items?") {
            return Err(PLAYLIST_ITEMS_FORBIDDEN.into());
        }
        Self::check(&mut resp)?;
        resp.body_mut().read_json().map(Some).map_err(|e| format!("bad response for {path}: {e}"))
    }

    fn send(&mut self, method: &str, path: &str, body: Option<serde_json::Value>) -> ApiResult<()> {
        let tok = self.token()?;
        let url = format!("{API}{path}");
        let auth = format!("Bearer {tok}");
        let result = match (method, body) {
            ("PUT", Some(b)) => self.agent.put(&url).header("Authorization", &auth).send_json(b),
            ("PUT", None) => self.agent.put(&url).header("Authorization", &auth).send_empty(),
            (_, Some(b)) => self.agent.post(&url).header("Authorization", &auth).send_json(b),
            (_, None) => self.agent.post(&url).header("Authorization", &auth).send_empty(),
        };
        let mut resp = result.map_err(|e| format!("network: {e}"))?;
        Self::check(&mut resp)
    }

    pub fn player(&mut self) -> ApiResult<Option<PlayerState>> {
        self.get_json("/me/player?additional_types=episode")
    }

    pub fn devices(&mut self) -> ApiResult<Vec<Device>> {
        Ok(self.get_json::<Devices>("/me/player/devices")?.map(|d| d.devices).unwrap_or_default())
    }

    pub fn playlists(&mut self) -> ApiResult<Vec<Playlist>> {
        let me = self.get_json::<Me>("/me")?.ok_or("Spotify didn't return your profile")?;
        let mut out = vec![Playlist {
            name: "Liked Songs".into(),
            uri: format!("spotify:user:{}:collection", me.id),
            images: vec![],
        }];
        let mut path = "/me/playlists?limit=50".to_owned();
        while let Some(page) = self.get_json::<Page<LibraryPlaylist>>(&path)? {
            out.extend(page.items.into_iter().flatten().filter_map(|entry| {
                entry.owner.filter(|owner| owner.id == me.id).map(|_| entry.playlist)
            }));
            let Some(next) = page.next else { break };
            path = next.strip_prefix(API).unwrap_or(&next).to_owned();
        }
        Ok(out)
    }

    pub fn play(&mut self) -> ApiResult<()> {
        self.send("PUT", "/me/player/play", None)
    }
    pub fn pause(&mut self) -> ApiResult<()> {
        self.send("PUT", "/me/player/pause", None)
    }
    pub fn next(&mut self) -> ApiResult<()> {
        self.send("POST", "/me/player/next", None)
    }
    pub fn prev(&mut self) -> ApiResult<()> {
        self.send("POST", "/me/player/previous", None)
    }
    pub fn seek(&mut self, ms: i64) -> ApiResult<()> {
        self.send("PUT", &format!("/me/player/seek?position_ms={ms}"), None)
    }
    pub fn volume(&mut self, pct: i64) -> ApiResult<()> {
        self.send("PUT", &format!("/me/player/volume?volume_percent={}", pct.clamp(0, 100)), None)
    }
    pub fn shuffle(&mut self, on: bool) -> ApiResult<()> {
        self.send("PUT", &format!("/me/player/shuffle?state={on}"), None)
    }
    pub fn repeat(&mut self, mode: &str) -> ApiResult<()> {
        self.send("PUT", &format!("/me/player/repeat?state={mode}"), None)
    }
    pub fn transfer(&mut self, device_id: &str, play: bool) -> ApiResult<()> {
        self.send("PUT", "/me/player", Some(serde_json::json!({ "device_ids": [device_id], "play": play })))
    }

    /// Picks where to play when nothing is active: the preferred device if it is
    /// still online, else the first one listed.
    pub fn fallback_device(&mut self, preferred: Option<&str>) -> ApiResult<String> {
        let devs = self.devices()?;
        devs.iter()
            .find(|d| d.is_active)
            .or_else(|| devs.iter().find(|d| d.id.as_deref() == preferred))
            .or_else(|| devs.first())
            .and_then(|d| d.id.clone())
            .ok_or_else(|| "No Spotify device is online. Open Spotify on your phone or PC.".into())
    }

    fn play_body(&mut self, body: serde_json::Value, preferred: Option<&str>) -> ApiResult<()> {
        match self.send("PUT", "/me/player/play", Some(body.clone())) {
            Err(e) if e == "NO_ACTIVE_DEVICE" => {
                let dev = self.fallback_device(preferred)?;
                self.send("PUT", &format!("/me/player/play?device_id={}", url_encode(&dev)), Some(body))
            }
            other => other,
        }
    }

    /// Resumes playback, waking up a device if none is active.
    pub fn resume(&mut self, preferred: Option<&str>) -> ApiResult<()> {
        match self.play() {
            Err(e) if e == "NO_ACTIVE_DEVICE" => {
                let dev = self.fallback_device(preferred)?;
                self.transfer(&dev, true)
            }
            other => other,
        }
    }

    /// Starts a playlist/album, or Liked Songs (`...:collection`), which some
    /// accounts can't start as a context, so it falls back to a track list.
    pub fn play_context(&mut self, uri: &str, preferred: Option<&str>) -> ApiResult<()> {
        let result = self.play_body(serde_json::json!({ "context_uri": uri }), preferred);
        if result.is_err() && uri.ends_with(":collection") {
            let uris = self.saved_track_uris()?;
            if uris.is_empty() {
                return Err("Your Liked Songs list is empty".into());
            }
            return self.play_body(serde_json::json!({ "uris": uris }), preferred);
        }
        result
    }

    fn saved_track_uris(&mut self) -> ApiResult<Vec<String>> {
        #[derive(Deserialize)]
        struct Saved {
            track: Option<Uri>,
        }
        #[derive(Deserialize)]
        struct Uri {
            uri: String,
        }
        Ok(self
            .get_json::<Page<Saved>>("/me/tracks?limit=50")?
            .map(|p| p.items.into_iter().flatten().filter_map(|s| s.track.map(|t| t.uri)).collect())
            .unwrap_or_default())
    }
}

/// Downloads an image (Spotify's CDN needs no auth) and returns it as RGB8,
/// resized to `size`x`size` (center-cropped) so the renderer never has to scale it.
pub fn fetch_image(agent: &ureq::Agent, url: &str, size: u32) -> ApiResult<(Vec<u8>, u32, u32)> {
    Ok(square(&fetch_decoded(agent, url)?, size))
}

/// Downloads and decodes an image.
pub fn fetch_decoded(agent: &ureq::Agent, url: &str) -> ApiResult<image::DynamicImage> {
    let mut resp = agent.get(url).call().map_err(|e| format!("image: {e}"))?;
    let bytes = resp.body_mut().read_to_vec().map_err(|e| format!("image: {e}"))?;
    image::load_from_memory(&bytes).map_err(|e| format!("image decode: {e}"))
}

/// Center-cropped `size`x`size` RGB8.
pub fn square(img: &image::DynamicImage, size: u32) -> (Vec<u8>, u32, u32) {
    let img = img.resize_to_fill(size, size, image::imageops::FilterType::Triangle).to_rgb8();
    let (w, h) = img.dimensions();
    (img.into_raw(), w, h)
}

/// Full-screen background made from the cover: blurred (by shrinking to 48x30 and
/// scaling back up), a little more saturated, and darker towards the bottom so white
/// text stays readable. Also returns the cover's average colour.
/// Colours derived from a cover for the Spotify page.
pub struct Palette {
    /// Page background (right side, behind the library panel).
    pub bg: [u8; 3],
    /// Library panel.
    pub panel: [u8; 3],
    /// Accent for the home card.
    pub tint: [u8; 3],
}

/// Background for the player side, made from the cover: blurred (shrunk to 32x40 and
/// scaled back up), more saturated, darker towards the bottom, and fading into the
/// solid page colour at its right edge. Only this side gets an image: large images
/// are slow to draw in the rotated software renderer, solid fills are cheap.
pub fn backdrop(img: &image::DynamicImage, w: u32, h: u32) -> ((Vec<u8>, u32, u32), Palette) {
    use image::imageops::{self, FilterType};
    let small = img.resize_to_fill(32, 40, FilterType::Triangle).to_rgb8();
    let small = imageops::blur(&small, 1.6);
    let n = (small.width() * small.height()) as u64;
    let sum = small.pixels().fold([0u64; 3], |a, p| [a[0] + p[0] as u64, a[1] + p[1] as u64, a[2] + p[2] as u64]);
    let avg = [(sum[0] / n) as f32, (sum[1] / n) as f32, (sum[2] / n) as f32];
    let lum = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    let saturate = |c: [f32; 3], k: f32| {
        let l = lum(c);
        c.map(|v| l + (v - l) * k)
    };
    // Page colour: the cover's average, saturated, with a fixed darkness so white text
    // is always readable whatever the cover.
    let vivid = saturate(avg, 1.5);
    let scale = 46.0 / vivid.iter().cloned().fold(1.0, f32::max);
    let bg_f = vivid.map(|v| (v * scale).clamp(0.0, 255.0));
    let bg = bg_f.map(|v| v as u8);
    let panel = bg_f.map(|v| (v * 0.62 + 4.0) as u8);

    let mut big = imageops::resize(&small, w, h, FilterType::Triangle);
    let fade = (w as f32 * 0.22).max(1.0);
    for (y, row) in big.rows_mut().enumerate() {
        let shade = 0.66 - 0.34 * (y as f32 / h as f32);
        for (x, p) in row.enumerate() {
            let c = saturate([p[0] as f32, p[1] as f32, p[2] as f32], 1.35).map(|v| v * shade);
            // Blend into the page colour over the last 22 % of the width.
            let t = ((x as f32 - (w as f32 - fade)) / fade).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            let o = [0, 1, 2].map(|i| (c[i] * (1.0 - t) + bg_f[i] * t).clamp(0.0, 255.0) as u8);
            *p = image::Rgb(o);
        }
    }
    ((big.into_raw(), w, h), Palette { bg, panel, tint: tint(avg.map(|v| v as u8)) })
}

/// A vivid but dark version of `c` for accents (home card gradient).
pub fn tint(c: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = c.map(|v| v as f32);
    let l = 0.299 * r + 0.587 * g + 0.114 * b;
    let sat = |v: f32| (l + (v - l) * 1.6).clamp(0.0, 255.0);
    let (r, g, b) = (sat(r), sat(g), sat(b));
    // Scale so the brightest channel is ~110: dark enough for white text.
    let k = 110.0 / r.max(g).max(b).max(1.0);
    [(r * k) as u8, (g * k) as u8, (b * k) as u8]
}

/// One row of a playlist's track list.
#[derive(Clone, Debug)]
pub struct TrackRow {
    pub name: String,
    pub artists: String,
    pub duration_ms: i64,
    pub uri: String,
    /// When it was added to the playlist (ISO 8601, sorts as text).
    pub added_at: String,
    /// Position in the playlist's own order.
    pub pos: usize,
}

#[derive(Deserialize)]
struct ItemsPage {
    #[serde(default)]
    items: Vec<Option<ItemEntry>>,
    next: Option<String>,
    total: Option<usize>,
}

/// `/playlists/{id}/tracks` uses `track`, the newer `/items` uses `item`; `/me/tracks` uses `track`.
#[derive(Deserialize)]
struct ItemEntry {
    track: Option<Item>,
    item: Option<Item>,
    added_at: Option<String>,
}

/// Where the next (older) batch of a track list comes from.
pub enum TrackCursor {
    Done,
    Liked { next: Option<String>, total: usize },
    /// Pages still to load, newest first; the first page (offset 0) was read up
    /// front for the total and comes last.
    Playlist { base: String, offsets: Vec<usize>, first: Vec<TrackRow> },
}

impl TrackCursor {
    pub fn done(&self) -> bool {
        match self {
            TrackCursor::Done => true,
            TrackCursor::Liked { next, .. } => next.is_none(),
            TrackCursor::Playlist { offsets, first, .. } => offsets.is_empty() && first.is_empty(),
        }
    }
}

/// Newest added first; same date keeps the later playlist position first.
fn sort_newest_first(rows: &mut [TrackRow]) {
    rows.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(b.pos.cmp(&a.pos)));
}

impl Client {
    /// Opens a track list and loads its **newest** songs only; `more_tracks` loads the
    /// next (older) batch when the user scrolls near the end. Returns the cursor, the
    /// first rows (newest added first) and the total number of songs.
    /// Playlists are read from their last page backwards, so newest come first;
    /// Liked Songs (`...:collection`) already come newest first.
    pub fn open_tracks(&mut self, uri: &str) -> ApiResult<(TrackCursor, Vec<TrackRow>, usize)> {
        if uri.ends_with(":collection") {
            let mut c = TrackCursor::Liked { next: Some("/me/tracks?limit=50".into()), total: 0 };
            let rows = self.more_tracks(&mut c)?;
            let total = match c { TrackCursor::Liked { total, .. } => total, _ => 0 };
            return Ok((c, rows, total));
        }
        let id = uri.rsplit(':').next().unwrap_or_default();
        let fields = "fields=items(added_at,track(name,uri,duration_ms,artists(name)),item(name,uri,duration_ms,artists(name))),next,total";
        const PAGE_SIZE: usize = 50;
        let query = format!("limit={PAGE_SIZE}&additional_types=track&{fields}");
        let mut base = format!("/playlists/{id}/items?{query}");
        let first_page = match self.get_json::<ItemsPage>(&base) {
            Err(e) if e == PLAYLIST_ITEMS_FORBIDDEN || e.starts_with("Spotify error 404:") => {
                // Older Spotify integrations can still use the tracks endpoint.
                base = format!("/playlists/{id}/tracks?{query}");
                self.get_json::<ItemsPage>(&base)
                    .map_err(|legacy| if e == PLAYLIST_ITEMS_FORBIDDEN { e } else { legacy })?
            }
            result => result?,
        };
        let Some(first_page) = first_page else { return Ok((TrackCursor::Done, Vec::new(), 0)) };
        let total = first_page.total.unwrap_or(0);
        let mut first = Vec::new();
        self.take_page(first_page, &mut first, 0);
        // Older pages wait until needed; the newest page is loaded now.
        let offsets: Vec<usize> = (1..total.div_ceil(PAGE_SIZE)).rev().map(|p| p * PAGE_SIZE).collect();
        let mut c = TrackCursor::Playlist { base, offsets, first };
        let mut rows = self.more_tracks(&mut c)?;
        // The last page can be nearly empty: fill at least a screen.
        while rows.len() < 30 && !c.done() {
            rows.extend(self.more_tracks(&mut c)?);
        }
        Ok((c, rows, total))
    }

    /// The next batch of older songs (empty when the list is complete).
    pub fn more_tracks(&mut self, c: &mut TrackCursor) -> ApiResult<Vec<TrackRow>> {
        let mut out = Vec::new();
        match c {
            TrackCursor::Done => {}
            TrackCursor::Liked { next, total } => {
                let Some(path) = next.take() else { return Ok(out) };
                if let Some(page) = self.get_json::<ItemsPage>(&path)? {
                    *total = page.total.unwrap_or(*total);
                    *next = self.take_page(page, &mut out, 0).0;
                }
            }
            TrackCursor::Playlist { base, offsets, first } => {
                if let Some(&offset) = offsets.first() {
                    if let Some(page) = self.get_json::<ItemsPage>(&format!("{base}&offset={offset}"))? {
                        self.take_page(page, &mut out, offset);
                    }
                    offsets.remove(0);
                } else {
                    out = std::mem::take(first);
                }
                sort_newest_first(&mut out);
            }
        }
        Ok(out)
    }

    /// Appends a page's playable tracks; returns (next page, items in the page).
    fn take_page(&self, p: ItemsPage, out: &mut Vec<TrackRow>, offset: usize) -> (Option<String>, usize) {
        let n = p.items.len();
        for (i, e) in p.items.into_iter().enumerate() {
            let Some(e) = e else { continue };
            let added_at = e.added_at.unwrap_or_default();
            let Some(t) = e.track.or(e.item) else { continue };
            if t.uri.is_empty() || t.uri.starts_with("spotify:local:") {
                continue;
            }
            out.push(TrackRow {
                artists: t.subtitle(),
                name: t.name,
                duration_ms: t.duration_ms,
                uri: t.uri,
                added_at,
                pos: offset + i,
            });
        }
        (p.next.map(|n| n.strip_prefix(API).unwrap_or(&n).to_string()), n)
    }

    /// Plays the list as shown (newest added first) starting at `index`, so
    /// next/previous follow what's on screen. Spotify accepts up to 100 uris.
    pub fn play_track(&mut self, uris: &[String], index: usize, preferred: Option<&str>) -> ApiResult<()> {
        let end = (index + 100).min(uris.len());
        let slice: Vec<&String> = uris[index.min(end)..end].iter().collect();
        let Some(first) = slice.first().cloned() else {
            return Err("This playlist has no playable songs".into());
        };
        // Name the starting song explicitly: with shuffle on, Spotify otherwise
        // starts at a random song of the list.
        self.play_body(serde_json::json!({ "uris": slice, "offset": { "uri": first } }), preferred)
    }
}

/// Picks the smallest image that is at least `min_width` wide (or the largest one).
pub fn pick_image(images: &[ImageRef], min_width: u32) -> Option<&str> {
    let mut sorted: Vec<&ImageRef> = images.iter().collect();
    sorted.sort_by_key(|i| i.width.unwrap_or(0));
    sorted
        .iter()
        .find(|i| i.width.unwrap_or(0) >= min_width)
        .or(sorted.last())
        .map(|i| i.url.as_str())
}
