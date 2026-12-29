//! What comes from the internet: orbits from CelesTrak and launches from Launch Library 2.
//! Downloads are kept in ~/.cache/assistant/space, so they survive restarts and an
//! outage: both services block clients that ask too often.

use super::sky::{Sat, now, parse_time};
use serde_json::Value;
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

pub struct Group {
    pub name: &'static str,
    id: &'static str,
    /// Globe size: how many Earth radii fit between the centre and the edge.
    pub zoom: f64,
}
pub const GROUPS: &[Group] = &[
    Group { name: "Brightest", id: "visual", zoom: 1.3 },
    Group { name: "Stations", id: "stations", zoom: 1.3 },
    Group { name: "Starlink", id: "starlink", zoom: 1.3 },
    Group { name: "GPS", id: "gps-ops", zoom: 4.6 },
    Group { name: "Geostationary", id: "geo", zoom: 5.6 },
];
pub const BRIGHT: usize = 0;
pub const STATIONS: usize = 1;

pub const ORBITS_LAST: f64 = 6.0 * 3600.0;
pub const LAUNCHES_LAST: f64 = 3600.0;

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(90))).build().into());

fn cache_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    PathBuf::from(home).join(".cache/assistant/space")
}

fn download(url: &str, most: u64) -> Result<Vec<u8>, String> {
    let plain = |e: ureq::Error| match e {
        ureq::Error::StatusCode(429 | 403) => "The service asked us to wait. It'll be tried again later.".to_string(),
        ureq::Error::StatusCode(c) => format!("The service answered with error {c}."),
        _ => "No answer. Check the Wi-Fi connection.".into(),
    };
    let mut r = HTTP.get(url).call().map_err(plain)?;
    r.body_mut().with_config().limit(most).read_to_vec().map_err(|_| "The download stopped halfway.".into())
}

/// The kept copy if it is newer than `lasts`, else a new one, else the old one.
/// Returns when it was downloaded too.
fn cached<T>(file: &str, url: &str, lasts: f64, read: impl Fn(&[u8]) -> Option<T>) -> Result<(T, f64), String> {
    let path = cache_dir().join(file);
    let old = || {
        let at = std::fs::metadata(&path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
        Some((at, std::fs::read(&path).ok()?))
    };
    if let Some((at, bytes)) = old().filter(|o| now() - o.0 < lasts)
        && let Some(v) = read(&bytes)
    {
        return Ok((v, at));
    }
    let new = download(url, 30_000_000).and_then(|b| read(&b).map(|v| (v, b)).ok_or("The service sent something unexpected.".into()));
    match new {
        Ok((v, bytes)) => {
            let tmp = path.with_extension("tmp");
            let saved = std::fs::create_dir_all(cache_dir()).and_then(|()| std::fs::write(&tmp, bytes)).and_then(|()| std::fs::rename(&tmp, &path));
            if let Err(e) = saved {
                eprintln!("space: can't keep {file}: {e}");
            }
            Ok((v, now()))
        }
        Err(e) => {
            eprintln!("space: {file}: {e}");
            old().and_then(|(at, b)| Some((read(&b)?, at))).ok_or(e)
        }
    }
}

fn read_orbits(json: &[u8]) -> Option<Vec<Sat>> {
    let all: Vec<Value> = serde_json::from_slice(json).ok()?;
    let sats: Vec<Sat> = all.into_iter().filter_map(|v| Sat::new(&serde_json::from_value(v).ok()?)).collect();
    (!sats.is_empty()).then_some(sats)
}

pub fn orbits(group: usize) -> Result<(Arc<Vec<Sat>>, f64), String> {
    let id = GROUPS[group].id;
    let url = format!("https://celestrak.org/NORAD/elements/gp.php?GROUP={id}&FORMAT=json");
    cached(&format!("{id}.json"), &url, ORBITS_LAST, read_orbits).map(|(s, at)| (Arc::new(s), at))
}

#[derive(Clone, Default, Debug)]
pub struct Launch {
    pub title: String,
    pub rocket: String,
    pub provider: String,
    pub site: String,
    pub about: String,
    pub status: String,
    pub time: Option<f64>,
    /// How exactly the time is known: "Minute", "Day", "Month"...
    pub precision: String,
    pub thumb: Option<String>,
    pub photo: Option<String>,
}

impl Launch {
    /// The time is known to the hour or better.
    pub fn timed(&self) -> bool {
        matches!(self.precision.as_str(), "Second" | "Minute" | "Hour")
    }
}

fn read_launches(json: &[u8]) -> Option<Vec<Launch>> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let text = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    let link = |v: &Value| v.as_str().filter(|u| u.starts_with("https://")).map(str::to_string);
    Some(
        v["results"]
            .as_array()?
            .iter()
            .map(|l| {
                let mission = text(&l["mission"]["name"]);
                let about = text(&l["mission"]["description"]);
                let rocket = text(&l["rocket"]["configuration"]["full_name"]);
                Launch {
                    title: if mission.is_empty() || mission == "Unknown Payload" { "Payload not announced".into() } else { mission },
                    rocket: if rocket.is_empty() { text(&l["name"]) } else { rocket },
                    provider: text(&l["launch_service_provider"]["name"]),
                    site: text(&l["pad"]["location"]["name"]),
                    about: if about.to_lowercase().starts_with("details tb") { String::new() } else { about.split_whitespace().collect::<Vec<_>>().join(" ") },
                    status: match l["status"]["name"].as_str().unwrap_or("") {
                        "Go for Launch" => "Confirmed".into(),
                        "To Be Confirmed" => "Not confirmed".into(),
                        "To Be Determined" => "Date may change".into(),
                        s => s.into(),
                    },
                    time: l["net"].as_str().and_then(parse_time),
                    precision: text(&l["net_precision"]["name"]),
                    thumb: link(&l["image"]["thumbnail_url"]).or_else(|| link(&l["image"]["image_url"])),
                    photo: link(&l["image"]["image_url"]),
                }
            })
            .collect(),
    )
}

pub fn launches() -> Result<(Vec<Launch>, f64), String> {
    cached("launches.json", "https://ll.thespacedevs.com/2.3.0/launches/upcoming/?limit=14&mode=normal", LAUNCHES_LAST, read_launches)
}

/// A picture cut to exactly `w` x `h`. Kept, so it is downloaded once.
/// Some originals are 10 MB: files over `most` bytes are given up on.
pub fn picture(url: &str, w: u32, h: u32, most: u64) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    use sha2::Digest;
    let key: String = sha2::Sha256::digest(url).iter().take(10).map(|b| format!("{b:02x}")).collect();
    let path = cache_dir().join(format!("{key}-{w}.jpg"));
    let img = match image::open(&path) {
        Ok(i) => i.to_rgb8(),
        Err(_) => {
            let bytes = download(url, most).ok()?;
            let img = image::load_from_memory(&bytes).ok()?.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgb8();
            let _ = img.save(&path);
            img
        }
    };
    (img.dimensions() == (w, h)).then(|| SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h))
}

/// Pictures of launches that are over.
pub fn tidy() {
    let old = |e: &std::fs::DirEntry| e.metadata().ok()?.modified().ok()?.elapsed().ok().map(|a| a > Duration::from_secs(30 * 86400));
    for e in std::fs::read_dir(cache_dir()).into_iter().flatten().flatten() {
        if e.path().extension().is_some_and(|x| x == "jpg") && old(&e) == Some(true) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_is_read_and_odd_ones_survive() {
        let json = br#"{"results":[{"name":"Falcon 9 | Demo","net":"2026-12-30T01:20:00Z","net_precision":{"name":"Minute"},"status":{"name":"Go for Launch"},
            "mission":{"name":"Demo","description":"Details TBD."},"rocket":{"configuration":{"full_name":"Falcon 9 Block 5"}},"pad":{"location":{"name":"Vandenberg"}},
            "image":{"image_url":"https://example.org/a.jpg","thumbnail_url":"file:///etc/passwd"}},{"name":"Rocket X","mission":null}]}"#;
        let l = read_launches(json).unwrap();
        assert_eq!((l[0].title.as_str(), l[0].status.as_str(), l[0].about.as_str(), l[0].time), ("Demo", "Confirmed", "", Some(1798593600.0)));
        assert!(l[0].timed() && l[0].thumb.as_deref() == Some("https://example.org/a.jpg"));
        assert_eq!((l[1].title.as_str(), l[1].rocket.as_str(), l[1].time), ("Payload not announced", "Rocket X", None));
        assert!(read_launches(b"<html>busy</html>").is_none() && read_orbits(b"[]").is_none());
    }
}
