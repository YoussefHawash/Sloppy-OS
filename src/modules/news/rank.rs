//! Finds the same story in several outlets, and puts what most of them report first.

use super::feed::Article;
use super::sources::{FEEDS, SECTIONS, Section};
use std::collections::{HashMap, HashSet};

pub struct Report {
    /// Index into `FEEDS`.
    pub feed: usize,
    pub article: Article,
    /// Sections and regions of all the feeds that carried it, one bit each.
    sections: u8,
    regions: u8,
    /// 1 at the top of its feed, 0 from the tenth place down.
    place: f64,
}

pub struct Story {
    /// The one shown first, then one per outlet, newest first.
    pub reports: Vec<Report>,
    pub section: Section,
    pub outlets: usize,
    pub time: f64,
    /// Outlets that filed it under each of `SECTIONS`.
    votes: [usize; 4],
    /// Outlets that filed it under each of `REGIONS`.
    regions: [usize; 5],
    place: f64,
    words: HashSet<String>,
}

impl Story {
    pub fn lead(&self) -> &Report {
        &self.reports[0]
    }
    pub fn in_section(&self, s: Section) -> bool {
        self.votes[index(s)] > 0
    }
    pub fn in_region(&self, r: usize) -> bool {
        self.regions[r] > 0
    }
    /// How much it matters now: outlets reporting it, how new it is, how high they put it.
    pub fn score(&self, now: f64) -> f64 {
        let age = (now - self.time) / 3600.0;
        // "What is sleep mode?" can wait.
        let title = self.lead().article.title.to_lowercase();
        let how_to = self.outlets == 1 && ["what ", "how ", "when ", "should ", "why your", "here's ", "here’s ", "don't ", "don’t "].iter().any(|w| title.starts_with(w));
        (self.outlets as f64).powf(0.85) * (1.0 + 0.4 * self.place) * (-age / self.section.lasts()).exp() * if how_to { 0.5 } else { 1.0 }
    }
    /// The same within one section: a world story that one tech site mentions isn't tech news.
    pub fn score_in(&self, s: Section, now: f64) -> f64 {
        let share = self.votes[index(s)] as f64 / self.votes.iter().max().copied().unwrap_or(1).max(1) as f64;
        self.score(now) * (share * share).max(0.05)
    }
    /// The same within a region: one paper in Cairo reporting on Washington isn't Middle East news.
    pub fn score_near(&self, r: usize, now: f64) -> f64 {
        let share = (self.regions[r] as f64 / self.outlets as f64 * 2.5).min(1.0);
        self.score(now) * (share * share).max(0.02)
    }
}

/// Puts the best first, but lets one big event take only so many of the first `most` places.
pub fn varied(mut list: Vec<(usize, f64)>, all: &[Story], most: usize) -> Vec<usize> {
    const VAGUE: &[&str] = &["trump", "us", "presid", "president", "hous", "house", "white", "ai", "court", "state", "world", "people", "report", "nasa", "spac", "space"];
    let mut spread: HashMap<&str, usize> = HashMap::new();
    for s in all {
        s.words.iter().for_each(|w| *spread.entry(w).or_default() += 1);
    }
    let mut out: Vec<usize> = Vec::new();
    while out.len() < most && !list.is_empty() {
        let (at, _) = list.iter().enumerate().max_by(|a, b| a.1.1.total_cmp(&b.1.1)).unwrap();
        let (i, _) = list.swap_remove(at);
        // A word in many stories that isn't always there: "Cuba" on the day of a strike.
        let topic: Vec<&String> = all[i].words.iter().filter(|w| spread[w.as_str()] >= 5 && !VAGUE.contains(&w.as_str())).collect();
        for (j, score) in &mut list {
            if topic.iter().any(|w| all[*j].words.contains(*w)) {
                *score *= 0.65;
            }
        }
        out.push(i);
    }
    out
}

fn index(s: Section) -> usize {
    SECTIONS.iter().position(|x| *x == s).unwrap_or(0)
}
fn bit(s: Section) -> u8 {
    1 << index(s)
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "are", "was", "were", "has", "have", "had", "not", "but", "his", "her", "their", "its", "our", "your", "you", "they", "who", "what",
    "when", "where", "why", "how", "will", "would", "could", "should", "can", "may", "might", "about", "after", "before", "over", "under", "into", "out", "off", "than", "then", "amid", "says",
    "said", "say", "more", "most", "new", "news", "live", "update", "video", "watch", "here", "just", "now", "all", "some", "him", "she", "been", "being", "get", "gets", "make", "makes", "year",
    "day", "week", "first", "last", "one", "two", "three", "top", "back", "way", "takes", "take", "2025", "2026", "2027", "today", "tells", "against", "via", "per", "own", "also", "still", "as",
    "at", "by", "in", "is", "it", "of", "on", "or", "to", "up", "we", "be", "an", "do", "if", "no", "so", "he", "my", "me",
];

/// The words of a headline that say what it is about.
fn words(title: &str) -> HashSet<String> {
    let low = title.to_lowercase().replace(['’', '\''], "'").replace("u.s.", "us ").replace("'s", "");
    low.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 1 && !STOP.contains(w))
        .map(|w| {
            // Crude, but the same for every outlet: strikes, strike, striking → strik.
            let mut w = w.to_string();
            if w.is_ascii() && w.len() > 4 {
                for end in ["ing", "ed", "es", "s", "e"] {
                    if w.len() - end.len() >= 4 && w.ends_with(end) {
                        w.truncate(w.len() - end.len());
                        break;
                    }
                }
            }
            w
        })
        .collect()
}

/// Two headlines this close (0 to 1) are about the same story …
const SAME: f64 = 0.36;
/// … when they were written within this many seconds.
const APART: f64 = 40.0 * 3600.0;

pub fn stories(feeds: &[(usize, Vec<Article>)], now: f64) -> Vec<Story> {
    // One entry per address: outlets put a story into several of their feeds.
    let mut reports: Vec<Report> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (feed, list) in feeds {
        let f = &FEEDS[*feed];
        let keep = if f.section == Section::Space { 7.0 } else { 3.0 } * 86400.0;
        for (i, a) in list.iter().filter(|a| now - a.time < keep).take(40).enumerate() {
            let (sections, regions, place) = (if f.witness() { 0 } else { bit(f.section) }, f.region.map_or(0, |r| 1 << r), (1.0 - i as f64 / 10.0).max(0.0));
            let mut known = |key: String, reports: &mut Vec<Report>| {
                let n = reports.len();
                let j = *seen.entry(key).or_insert(n);
                if j < n {
                    let r = &mut reports[j];
                    (r.sections, r.regions, r.place) = (r.sections | sections, r.regions | regions, r.place.max(place));
                }
                j < n
            };
            let address = a.url.split(['?', '#']).next().unwrap_or("").to_string();
            let headline = format!("{} {}", f.outlet, a.title.to_lowercase());
            // Both keys must be noted, or a repeat under the other one would slip through.
            let (by_address, by_headline) = (known(address, &mut reports), known(headline, &mut reports));
            if !by_address && !by_headline {
                reports.push(Report { feed: *feed, article: a.clone(), sections, regions, place });
            }
        }
    }
    let n = reports.len();

    // Rare words weigh more than common ones.
    let bags: Vec<HashSet<String>> = reports.iter().map(|r| words(&r.article.title)).collect();
    let mut lists: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, b) in bags.iter().enumerate() {
        for w in b {
            lists.entry(w).or_default().push(i);
        }
    }
    let weight = |w: &str| (n as f64 / lists[w].len() as f64).ln().max(0.1).powi(2);
    let size: Vec<f64> = bags.iter().map(|b| b.iter().map(|w| weight(w)).sum::<f64>().sqrt().max(0.1)).collect();
    let alike = |i: usize| {
        let mut near: HashMap<usize, (f64, usize)> = HashMap::new();
        for w in &bags[i] {
            let k = weight(w);
            for &j in lists[w.as_str()].iter().filter(|j| **j != i) {
                let e = near.entry(j).or_default();
                (e.0, e.1) = (e.0 + k, e.1 + 1);
            }
        }
        let close = |(j, (sum, shared)): (usize, (f64, usize))| {
            let near = (reports[i].article.time - reports[j].article.time).abs() < APART;
            (shared > 1 && near).then(|| (j, sum / (size[i] * size[j]) * if shared == 2 { 0.75 } else { 1.0 }))
        };
        near.into_iter().filter_map(close).collect::<HashMap<usize, f64>>()
    };
    let near: Vec<HashMap<usize, f64>> = (0..n).map(alike).collect();

    // The closest pairs first; groups join when they are alike on average, so that one
    // headline in between can't tie two different stories together.
    let mut pairs: Vec<(usize, usize, f64)> = near.iter().enumerate().flat_map(|(i, m)| m.iter().filter(move |(j, s)| i < **j && **s >= SAME).map(move |(j, s)| (i, *j, *s))).collect();
    pairs.sort_by(|a, b| b.2.total_cmp(&a.2).then((a.0, a.1).cmp(&(b.0, b.1))));
    let mut group: Vec<usize> = (0..n).collect();
    let mut members: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    for (i, j, _) in pairs {
        let (a, b) = (group[i], group[j]);
        if a == b {
            continue;
        }
        let sum: f64 = members[a].iter().flat_map(|x| members[b].iter().map(|y| near[*x].get(y).copied().unwrap_or(0.0))).sum();
        if sum / (members[a].len() * members[b].len()) as f64 >= SAME * 0.6 {
            let moved = std::mem::take(&mut members[b]);
            moved.iter().for_each(|m| group[*m] = a);
            members[a].extend(moved);
        }
    }

    let mut slots: Vec<Option<Report>> = reports.into_iter().map(Some).collect();
    let mut out: Vec<Story> = members.into_iter().filter(|m| !m.is_empty()).filter_map(|m| {
        // How typical each headline is of the group.
        let typical = |i: &usize| m.iter().map(|j| near[*i].get(j).copied().unwrap_or(0.0)).sum::<f64>();
        story(m.iter().filter_map(|i| Some((slots[*i].take()?, typical(i)))).collect())
    }).collect();
    out.sort_by(|a, b| b.score(now).total_cmp(&a.score(now)));
    out
}

fn story(mut all: Vec<(Report, f64)>) -> Option<Story> {
    let votes = SECTIONS.map(|s| all.iter().filter(|(r, _)| r.sections & bit(s) != 0).map(|(r, _)| FEEDS[r.feed].outlet).collect::<HashSet<_>>().len());
    // On a tie the narrower subject wins over "World".
    let section = SECTIONS.into_iter().rev().max_by_key(|s| votes[index(*s)]).filter(|s| votes[index(*s)] > 0)?;
    let regions = std::array::from_fn(|i| all.iter().filter(|(r, _)| r.regions & (1 << i) != 0).map(|(r, _)| FEEDS[r.feed].outlet).collect::<HashSet<_>>().len());
    let place = all.iter().map(|(r, _)| r.place).fold(0.0, f64::max);
    // The best to read: opens on the tablet, has a picture, comes from the right section.
    let odd = |a: &Article| {
        let t = a.title.to_lowercase();
        a.url.contains("/video") || a.url.contains("/tv-shows/") || ["video", "briefing", "live updates", "as it happened", "photos"].iter().any(|w| t.contains(w))
    };
    let newest = all.iter().map(|(r, _)| r.article.time).fold(0.0, f64::max);
    // Every 5 hours behind the newest report cost a point: the story may have moved on.
    let behind = |a: &Article| ((newest - a.time) / 18000.0) as i32;
    let best = |(r, typical): &(Report, f64)| ((!odd(&r.article) as u8 * 3 + FEEDS[r.feed].readable as u8 * 2 + r.article.image.is_some() as u8 * 2 + (r.sections & bit(section) != 0) as u8 + (r.article.summary.len() > 60) as u8) as i32 - behind(&r.article), *typical);
    all.sort_by(|a, b| best(b).partial_cmp(&best(a)).unwrap_or(std::cmp::Ordering::Equal));
    let mut all: Vec<Report> = all.into_iter().map(|r| r.0).collect();
    all[1..].sort_by(|a, b| b.article.time.total_cmp(&a.article.time));
    let mut names = HashSet::new();
    all.retain(|r| names.insert(FEEDS[r.feed].outlet));
    let words = words(&all[0].article.title);
    Some(Story { outlets: all.len(), time: all.iter().map(|r| r.article.time).fold(0.0, f64::max), reports: all, section, votes, regions, place, words })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(title: &str, url: &str, hours: f64) -> Article {
        Article { title: title.into(), url: url.into(), time: 1e6 - hours * 3600.0, ..Default::default() }
    }
    fn feed(outlet: &str, s: Section) -> usize {
        FEEDS.iter().position(|f| f.outlet == outlet && f.section == s).unwrap()
    }

    #[test]
    fn one_story_from_several_outlets() {
        use Section::*;
        let other = ["Volcano erupts", "Tiger found", "Museum opens", "Bridge falls", "Comet appears", "Chess champion", "Whale stranded", "Opera cancelled", "Bakery robbed", "Glacier melts"];
        let feeds = vec![
            (feed("NPR", World), other.iter().enumerate().map(|(i, t)| a(t, &format!("https://n.org/w{i}"), 60.0)).collect()),
            (feed("CNN", Politics), vec![a("Senate passes deal to end government shutdown", "https://g.org/1", 2.0), a("Snowfall in Kashmir", "https://g.org/2", 1.0)]),
            (feed("NPR", Politics), vec![a("Senate passes shutdown deal after marathon vote", "https://n.org/1", 2.0), a("Judge blocks tariff order", "https://n.org/2", 1.0)]),
            (feed("CBS News", Politics), vec![a("Shutdown deal passes the Senate in late-night vote", "https://c.org/1?x=1", 3.0)]),
            (feed("BBC", World), vec![a("US Senate passes deal to end shutdown", "https://b.org/1", 1.0), a("Floods hit Mozambique", "https://b.org/2", 30.0)]),
            (FEEDS.iter().position(|f| f.outlet == "BBC" && f.region == Some(1)).unwrap(), vec![a("Floods hit Mozambique", "https://b.org/2?at=rss", 30.0)]),
        ];
        let s = stories(&feeds, 1e6);
        assert_eq!(s.len(), 13); // without CNN's snowfall
        assert_eq!((s[0].outlets, s[0].section), (4, Politics));
        assert!(s[0].in_section(World) && s[0].in_section(Politics) && !s[0].in_section(Tech));
        let floods = s.iter().find(|x| x.lead().article.title.starts_with("Floods")).unwrap();
        assert!(floods.outlets == 1 && floods.in_region(1) && !floods.in_region(0));
        assert!(stories(&[], 0.0).is_empty());
        assert_eq!(varied(vec![(0, 1.0), (1, 3.0), (2, 2.0)], &s, 2), [1, 2]);
    }
}
