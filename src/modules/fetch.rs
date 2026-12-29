//! Downloads for modules that show things from the web (Space, News), and pictures cut to
//! the size they are shown at, kept in ~/.cache/assistant/<module>.

use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

/// Says what this is instead of posing as a browser. Outlets that refuse it are left alone.
const AGENT: &str = "SloppyOS/1.0 (personal feed reader)";

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        .https_only(true)
        .user_agent(AGENT)
        .build()
        .into()
});

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub fn cache_dir(module: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
    PathBuf::from(home).join(".cache/assistant").join(module)
}

/// At most `most` bytes from `url`.
pub fn download(url: &str, most: u64) -> Result<Vec<u8>, String> {
    download_with(url, most, &[])
}

pub fn download_with(url: &str, most: u64, headers: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let plain = |e: ureq::Error| match e {
        ureq::Error::StatusCode(429 | 403) => "The service asked us to wait. It'll be tried again later.".to_string(),
        ureq::Error::StatusCode(c) => format!("The service answered with error {c}."),
        _ => "No answer. Check the Wi-Fi connection.".into(),
    };
    let mut r = headers.iter().fold(HTTP.get(url), |r, (k, v)| r.header(*k, *v)).call().map_err(plain)?;
    r.body_mut().with_config().limit(most).read_to_vec().map_err(|_| "The download stopped halfway.".into())
}

/// Write a file in one go, so a power cut can't leave half of it.
pub fn keep(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

/// A picture cut to exactly `w` x `h`. Kept, so it is downloaded once.
/// Some originals are 10 MB: files over `most` bytes are given up on.
pub fn picture(module: &str, url: &str, w: u32, h: u32, most: u64) -> Option<SharedPixelBuffer<Rgb8Pixel>> {
    use sha2::Digest;
    let key: String = sha2::Sha256::digest(url).iter().take(10).map(|b| format!("{b:02x}")).collect();
    let path = cache_dir(module).join(format!("{key}-{w}.jpg"));
    let img = match image::open(&path) {
        Ok(i) => i.to_rgb8(),
        Err(_) => {
            let bytes = download(url, most).ok()?;
            let img = image::load_from_memory(&bytes).ok().filter(|i| i.width() > 60 && i.height() > 60)?.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgb8();
            let mut jpg = Vec::new();
            if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 85).encode_image(&img).is_ok() {
                let _ = keep(&path, &jpg);
            }
            img
        }
    };
    (img.dimensions() == (w, h)).then(|| SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h))
}

/// Throw away pictures kept for longer than `days`.
pub fn tidy(module: &str, days: u64) {
    let old = |e: &std::fs::DirEntry| e.metadata().ok()?.modified().ok()?.elapsed().ok().map(|a| a > Duration::from_secs(days * 86400));
    for e in std::fs::read_dir(cache_dir(module)).into_iter().flatten().flatten() {
        if e.path().extension().is_some_and(|x| x == "jpg") && old(&e) == Some(true) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
