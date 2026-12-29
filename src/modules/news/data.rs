//! Downloads: feeds, article pages, and which TV channels are live on YouTube.

use super::feed::{self, Article};
use super::sources::{CHANNELS, FEEDS};
use crate::modules::fetch::{cache_dir, download, download_with, keep};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Feeds are asked again after this many seconds, channels less often.
pub const FEEDS_LAST: f64 = 600.0;
pub const LIVE_LASTS: f64 = 900.0;

/// The last news, so there is something to read before the first download is done.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Kept {
    pub at: f64,
    /// By feed address.
    feeds: HashMap<String, Vec<Article>>,
}

impl Kept {
    pub fn load() -> Self {
        std::fs::read(cache_dir("news").join("feeds.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn lists(&self) -> Vec<(usize, Vec<Article>)> {
        FEEDS.iter().enumerate().filter_map(|(i, f)| Some((i, self.feeds.get(f.url)?.clone()))).collect()
    }
}

/// Runs `job(i)` for 0..n on a few threads.
pub fn spread(n: usize, threads: usize, job: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads.min(n) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    job(i);
                }
            });
        }
    });
}

/// Every feed again. One that doesn't answer keeps its last articles; if none does, that's
/// an error. `progress` gets the number done.
pub fn refresh(old: &Kept, now: f64, progress: impl Fn(usize) + Sync) -> Result<Kept, String> {
    let done = AtomicUsize::new(0);
    let new = Mutex::new(HashMap::new());
    let problem = Mutex::new(String::new());
    spread(FEEDS.len(), 6, |i| {
        let url = FEEDS[i].url;
        let list = match url.strip_prefix("google:") {
            Some(q) => {
                let q: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
                download(&format!("https://news.google.com/rss/search?q={q}&hl=en-US&gl=US&ceid=US:en"), 4_000_000).map(|b| feed::parse(&b, now).map(feed::tidy_google))
            }
            None => download(url, 4_000_000).map(|b| feed::parse(&b, now)),
        };
        match list {
            Ok(Some(l)) => {
                new.lock().unwrap().insert(url.to_string(), l.into_iter().take(60).collect::<Vec<_>>());
            }
            Ok(None) => eprintln!("news: {url}: not a feed, or nothing in it"),
            Err(e) => {
                eprintln!("news: {url}: {e}");
                *problem.lock().unwrap() = e;
            }
        }
        progress(done.fetch_add(1, Ordering::Relaxed) + 1);
    });
    let new = new.into_inner().unwrap();
    if new.is_empty() {
        return Err(problem.into_inner().unwrap());
    }
    let mut feeds: HashMap<String, Vec<Article>> = old.feeds.iter().filter(|(u, _)| FEEDS.iter().any(|f| f.url == *u)).map(|(u, l)| (u.clone(), l.clone())).collect();
    feeds.extend(new);
    let kept = Kept { at: now, feeds };
    if let Err(e) = serde_json::to_vec(&kept).map_err(|e| e.to_string()).and_then(|b| keep(&cache_dir("news").join("feeds.json"), &b).map_err(|e| e.to_string())) {
        eprintln!("news: keeping the feeds: {e}");
    }
    Ok(kept)
}

/// The text of an article page, and its picture. Err says why there is none.
pub fn article(url: &str) -> Result<(Vec<String>, Option<String>), String> {
    let page = download(url, 6_000_000).map_err(|e| if e.contains("asked us") || e.contains("error 4") { "This outlet doesn't let the tablet read its pages.".to_string() } else { e })?;
    let page = String::from_utf8_lossy(&page);
    Ok((feed::paragraphs(&page).ok_or("There is no readable text on this page.")?, feed::page_picture(&page)))
}

/// The picture of an article whose feed has none.
pub fn picture_of(url: &str) -> Option<String> {
    feed::page_picture(&String::from_utf8_lossy(&download(url, 6_000_000).ok()?))
}

/// What a channel is streaming now; None when it isn't live.
pub fn live(channel: usize) -> Result<Option<String>, String> {
    // The cookie declines all optional cookies; without an answer YouTube shows only that question.
    let page = download_with(&format!("https://www.youtube.com/@{}/live", CHANNELS[channel].handle), 6_000_000, &[("Cookie", "SOCS=CAI")])?;
    let page = String::from_utf8_lossy(&page);
    if !(page.contains(r#"rel="canonical" href="https://www.youtube.com/watch?v="#) && page.contains(r#""isLive":true"#)) {
        return Ok(None);
    }
    let title = page.split("<title>").nth(1).and_then(|t| t.split("</title>").next()).unwrap_or("");
    let title = feed::plain(title);
    let title = title.strip_suffix("- YouTube").unwrap_or(&title);
    Ok(Some(title.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()))
}

/// Outlets serve their pictures in several sizes: ask for one near what is shown.
pub fn sized(url: &str, width: u32) -> String {
    let after = |mark: &str, end: &str, new: &str| {
        let i = url.find(mark)? + mark.len();
        let e = i + url[i..].find(end)?;
        Some(format!("{}{new}{}", &url[..i], &url[e..]))
    };
    let small = width < 500;
    let pick = |s: &'static str, l: &'static str| if small { s } else { l };
    let new = match () {
        _ if url.contains("ichef.bbci.co.uk") => after("/standard/", "/", pick("480", "1024")),
        _ if url.contains("s.france24.com") => after("/w:", "/", pick("400", "1280")),
        _ if url.contains("e3.365dm.com") => after("/1920x1080", "/", "").map(|u| u.replace("/1920x1080/", pick("/384x216/", "/1096x616/"))),
        _ if url.contains("foxnews.com") => Some(url.replace("/1200/675/", pick("/480/270/", "/1200/675/"))),
        _ if url.contains("futurecdn.net") => Some(url.replace("-1920-80.", pick("-480-80.", "-1200-80."))),
        _ if url.contains("b-cdn.net/csz") => Some(url.replace("/tmb/", "/800a/")),
        _ if url.contains("i0.wp.com") => url.split('?').next().map(|u| format!("{u}?w={}&ssl=1", pick("480", "1200"))),
        _ if url.contains("images-assets.nasa.gov") => Some(url.replace("~orig.", "~medium.").replace("~large.", "~medium.")),
        _ if url.contains("npr.brightspotcdn.com") => after("/resize/", "/", pick("640", "1280")),
        _ if url.contains("platform.theverge.com") && url.contains('?') => Some(format!("{url}&w={}", pick("640", "1280"))),
        _ if url.contains("www.nasa.gov") => url.split("?w=").next().map(|u| format!("{u}?w={}", pick("640", "1280"))),
        _ if url.contains("media.wired.com") => Some(url.replace("/master/pass/", pick("/master/w_640,c_limit/", "/master/w_1280,c_limit/"))),
        _ => None,
    };
    new.unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_near_the_size_shown() {
        assert_eq!(sized("https://ichef.bbci.co.uk/ace/standard/240/cps/a.jpg", 264), "https://ichef.bbci.co.uk/ace/standard/480/cps/a.jpg");
        assert_eq!(sized("https://e3.365dm.com/26/12/1920x1080/a.jpg", 264), "https://e3.365dm.com/26/12/384x216/a.jpg");
        assert_eq!(sized("https://npr.brightspotcdn.com/crop/1x1+0+0/resize/5986x3990!/quality/85/?url=x", 264), "https://npr.brightspotcdn.com/crop/1x1+0+0/resize/640/quality/85/?url=x");
        assert_eq!(sized("https://example.org/a.jpg", 264), "https://example.org/a.jpg");
    }
}
