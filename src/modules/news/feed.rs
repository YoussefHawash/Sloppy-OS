//! Reading feeds (RSS, RDF, Atom) and article pages into plain text.

use chrono::DateTime;
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub struct Article {
    pub title: String,
    pub url: String,
    pub summary: String,
    pub image: Option<String>,
    /// Unix seconds.
    pub time: f64,
}

const MEDIA: &str = "http://search.yahoo.com/mrss/";

/// Only secure links to public names: a feed must not send the tablet to a machine at home.
pub fn web_link(s: &str) -> Option<String> {
    let s = entities(s.trim());
    let host = url::Url::parse(&s).ok().filter(|u| u.scheme() == "https" && u.port().is_none() && u.username().is_empty())?.host_str()?.to_string();
    let last = host.rsplit('.').next()?;
    let public = host.contains('.') && last.len() > 1 && last.chars().all(|c| c.is_ascii_alphabetic()) && !matches!(last, "local" | "lan" | "internal" | "home" | "localhost");
    (public && !s.contains(char::is_whitespace)).then_some(s)
}

/// `&amp;`, `&#8217;` and friends.
pub fn entities(s: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("amp", "&"), ("lt", "<"), ("gt", ">"), ("quot", "\""), ("apos", "'"), ("nbsp", " "), ("rsquo", "’"), ("lsquo", "‘"), ("rdquo", "”"), ("ldquo", "“"),
        ("ndash", "–"), ("mdash", "—"), ("hellip", "…"), ("bull", "•"), ("middot", "·"), ("copy", "©"), ("reg", "®"), ("trade", "™"), ("pound", "£"), ("euro", "€"),
        ("yen", "¥"), ("cent", "¢"), ("deg", "°"), ("frac12", "½"), ("times", "×"), ("eacute", "é"), ("Eacute", "É"), ("egrave", "è"), ("ecirc", "ê"), ("agrave", "à"),
        ("aacute", "á"), ("acirc", "â"), ("atilde", "ã"), ("auml", "ä"), ("aring", "å"), ("ccedil", "ç"), ("iacute", "í"), ("icirc", "î"), ("iuml", "ï"), ("ntilde", "ñ"),
        ("oacute", "ó"), ("ocirc", "ô"), ("otilde", "õ"), ("ouml", "ö"), ("Ouml", "Ö"), ("uacute", "ú"), ("uuml", "ü"), ("Uuml", "Ü"), ("szlig", "ß"), ("oslash", "ø"),
        ("thinsp", " "), ("ensp", " "), ("emsp", " "), ("zwnj", ""), ("shy", ""),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let read = end.and_then(|e| {
            let name = &rest[1..e];
            match name.strip_prefix('#') {
                Some(n) => {
                    let code = n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())?;
                    char::from_u32(code).filter(|c| !c.is_control()).map(String::from)
                }
                None => NAMES.iter().find(|x| x.0 == name).map(|x| x.1.to_string()),
            }
        });
        match (read, end) {
            (Some(t), Some(e)) => {
                out.push_str(&t);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn find_ci(s: &str, what: &str, from: usize) -> Option<usize> {
    let (s, w) = (s.as_bytes(), what.as_bytes());
    (from..(s.len() + 1).saturating_sub(w.len())).find(|&i| s[i..i + w.len()].eq_ignore_ascii_case(w))
}

/// Cut out `<tag …>…</tag>` for every tag in `tags`.
fn without(html: &str, tags: &[&str]) -> String {
    let mut s = html.to_string();
    for t in tags {
        let (open, close) = (format!("<{t}"), format!("</{t}"));
        let mut out = String::with_capacity(s.len());
        let mut at = 0;
        while let Some(i) = find_ci(&s, &open, at) {
            let after = s.as_bytes().get(i + open.len()).copied().unwrap_or(b'>');
            if after.is_ascii_alphanumeric() || after == b'-' {
                out.push_str(&s[at..i + open.len()]);
                at = i + open.len();
                continue;
            }
            out.push_str(&s[at..i]);
            let end = find_ci(&s, &close, i).and_then(|e| s[e..].find('>').map(|g| e + g + 1));
            // Never closed: drop the opening tag only.
            at = end.or_else(|| s[i..].find('>').map(|g| i + g + 1)).unwrap_or(s.len());
        }
        out.push_str(&s[at..]);
        s = out;
    }
    s
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag = rest[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!' || c == '?');
        match rest[i..].find('>').filter(|_| tag) {
            Some(e) => {
                // Links and emphasis sit inside words; everything else separates them.
                let name = rest[i + 1..i + e].trim_start_matches('/').split([' ', '/', '\n']).next().unwrap_or("").to_ascii_lowercase();
                if !matches!(name.as_str(), "a" | "b" | "i" | "em" | "strong" | "span" | "sup" | "sub" | "u" | "mark" | "abbr") {
                    out.push(' ');
                }
                rest = &rest[i + e + 1..];
            }
            None => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out + rest
}

/// HTML to one line of text.
pub fn plain(html: &str) -> String {
    let s = entities(&strip_tags(html));
    // Feeds often escape twice.
    let s = if s.contains('<') || s.contains('&') { entities(&strip_tags(&s)) } else { s };
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shorten(s: String, most: usize) -> String {
    if s.chars().count() <= most {
        return s;
    }
    let cut: String = s.chars().take(most).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |c| c.0);
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

fn time_of(s: &str) -> Option<f64> {
    let s = s.trim();
    DateTime::parse_from_rfc2822(s).or_else(|_| DateTime::parse_from_rfc3339(s)).ok().map(|d| d.timestamp() as f64)
}

/// Text of the first of `names` that has any. Media descriptions don't count.
fn child(n: Node, names: &[&str]) -> String {
    for name in names {
        for c in n.children().filter(|c| c.tag_name().name() == *name && c.tag_name().namespace() != Some(MEDIA)) {
            let t: String = c.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect();
            if !t.trim().is_empty() {
                return t;
            }
        }
    }
    String::new()
}

fn image_of(n: Node, body: &str) -> Option<String> {
    let mut best: Option<(i64, String)> = None;
    for m in n.descendants() {
        let name = m.tag_name().name();
        let media = m.tag_name().namespace() == Some(MEDIA) && (name == "content" || name == "thumbnail");
        if !(media || name == "enclosure") {
            continue;
        }
        let kind = m.attribute("type").or(m.attribute("medium")).unwrap_or("image");
        let Some(url) = m.attribute("url").and_then(web_link).filter(|_| kind.starts_with("image")) else { continue };
        let w = m.attribute("width").and_then(|w| w.parse::<f64>().ok()).unwrap_or(0.0) as i64;
        let score = if w <= 1000 { w } else { 1 }; // sharp, but not huge
        if best.as_ref().is_none_or(|b| score > b.0) {
            best = Some((score, url));
        }
    }
    best.map(|b| b.1).or_else(|| {
        let body = if body.contains("<img") { body.to_string() } else { entities(body) };
        let source = |tag: &str| {
            let tag = &tag[..tag.find('>')?];
            let src = &tag[find_ci(tag, " src=", 0)? + 5..];
            let quote = src.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            web_link(src[1..].split(quote).next()?)
        };
        // Some are single dots that count readers.
        body.split("<img").skip(1).filter_map(source).find(|u| !["pixel", "/tracking", "counter"].iter().any(|w| u.contains(w)))
    })
}

/// Shopping and puzzles that outlets mix into their news.
fn filler(title: &str) -> bool {
    let t = title.to_lowercase();
    ["% off", " deals", "deal:", "coupon", "promo code", "save $", "cheapest", "gift guide", "best gifts", "today's wordle", "connections hints", "crossword", "horoscope", "lottery numbers", "newsletter:", "cramer", ". and, ", "quote of the day", "best price", "| letter", "| brief letters"]
        .iter()
        .any(|w| t.contains(w))
}

pub fn parse(xml: &[u8], now: f64) -> Option<Vec<Article>> {
    let text = String::from_utf8_lossy(xml);
    let doc = Document::parse(text.trim_start_matches('\u{feff}').trim_start()).ok()?;
    let mut out: Vec<Article> = Vec::new();
    for n in doc.descendants().filter(|n| matches!(n.tag_name().name(), "item" | "entry")) {
        let link = web_link(&child(n, &["link"])).or_else(|| {
            let alternate = |l: &Node| l.tag_name().name() == "link" && l.attribute("rel").unwrap_or("alternate") == "alternate";
            n.children().filter(alternate).find_map(|l| web_link(l.attribute("href")?))
        });
        let title = shorten(plain(&child(n, &["title"])), 220);
        let (Some(url), false) = (link, title.is_empty() || filler(&title)) else { continue };
        if url.contains("/sports/") {
            continue;
        }
        let body = child(n, &["description", "summary", "encoded", "content"]);
        let mut summary = plain(&body);
        if let Some(i) = summary.rfind("The post ").filter(|&i| summary[i..].contains(" appeared first on ")) {
            summary.truncate(i); // WordPress footer
        }
        // A date in the future is a mistake; one that is missing is probably a few hours old.
        let time = time_of(&child(n, &["pubDate", "date", "published", "updated"])).map_or(now - 6.0 * 3600.0, |t| t.min(now));
        let pictures = ["description", "summary", "encoded", "content"].map(|c| child(n, &[c])).join("\n");
        out.push(Article { image: image_of(n, &pictures), summary: shorten(summary.trim().into(), 420), title, url, time });
    }
    (!out.is_empty()).then_some(out)
}

/// Google News adds " - Outlet" to titles and lists section pages too.
pub fn tidy_google(list: Vec<Article>) -> Vec<Article> {
    let junk = ["| latest", "latest news", "live updates and news", "photos of", "| ap news"];
    list.into_iter()
        .filter_map(|mut a| {
            if let Some((t, _)) = a.title.rsplit_once(" - ").filter(|x| x.1.len() < 40) {
                a.title = t.trim().to_string();
            }
            if let Some((t, _)) = a.title.split_once(" | ") {
                a.title = t.trim().to_string();
            }
            let low = a.title.to_lowercase();
            (a.summary, a.image) = (String::new(), None);
            (a.title.len() > 24 && !junk.iter().any(|j| low.contains(j))).then_some(a)
        })
        .collect()
}

// ---------------------------------------------------------------- article pages

/// The paragraphs of an article page, or None when there is no readable text in it.
pub fn paragraphs(html: &str) -> Option<Vec<String>> {
    let good = |v: Vec<String>| {
        let mut seen = std::collections::HashSet::new();
        let v: Vec<String> = v.into_iter().filter(|p| !boilerplate(p) && seen.insert(p.clone())).take(90).collect();
        (v.len() > 1 && v.iter().map(String::len).sum::<usize>() > 500).then_some(v)
    };
    from_paragraph_tags(html).and_then(good).or_else(|| good(from_json(html)?))
}

/// The picture a page shows when it is shared.
pub fn page_picture(html: &str) -> Option<String> {
    let at = html.find("\"og:image\"").or_else(|| html.find("'og:image'"))?;
    let tag = &html[html[..at].rfind('<')?..];
    let tag = &tag[..tag.find('>')?];
    let v = &tag[find_ci(tag, "content=", 0)? + 8..];
    let quote = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    web_link(v[1..].split(quote).next()?)
}

fn boilerplate(p: &str) -> bool {
    let low = p.to_lowercase();
    const START: &[&str] = &[
        "sign up", "subscribe", "follow us", "follow bbc", "advertisement", "copyright", "©", "all rights reserved", "read more", "click here", "get the latest", "download the",
        "watch:", "listen:", "photo:", "image credit", "image:", "credit:", "related:", "enter your email", "by clicking", "we use cookies", "this site", "join ", "if you buy", "when you purchase",
        "breaking space news", "get our", "your support", "this article was amended", "thank you for", "already have an account", "by submitting", "share this", "send us", "to display this content", "one of your browser", "discover special offers", "npr does not offer", "go to bbc", "or listen",
    ];
    const IN: &[&str] = &["privacy policy", "terms of service", "terms of use", "all rights reserved", "affiliate commission", "newsletter", "enable javascript", "may not be reproduced", "story tips can be sent"];
    p.chars().count() < 90 && !p.ends_with(['.', '?', '!', '”', '"']) || START.iter().any(|s| low.starts_with(s)) || (p.len() < 320 && IN.iter().any(|s| low.contains(s)))
}

/// Many outlets put the text into the page's description for search engines.
fn from_json(html: &str) -> Option<Vec<String>> {
    let at = html.find("\"articleBody\"")? + 13;
    let rest = html[at..].trim_start().strip_prefix(':')?.trim_start();
    let body = serde_json::Deserializer::from_str(rest).into_iter::<String>().next()?.ok()?;
    let lines: Vec<String> = body.split('\n').map(plain).filter(|l| !l.is_empty()).collect();
    if lines.len() > 3 {
        return Some(lines);
    }
    // One long block: break it every few sentences.
    let (mut out, mut now) = (Vec::new(), String::new());
    for s in lines.join(" ").split_inclusive(". ") {
        now.push_str(s);
        if now.len() > 320 {
            out.push(std::mem::take(&mut now).trim().to_string());
        }
    }
    out.push(now.trim().to_string());
    Some(out)
}

fn from_paragraph_tags(html: &str) -> Option<Vec<String>> {
    let s = without(html, &["script", "style", "noscript", "svg", "nav", "footer", "aside", "form", "button", "figure", "template", "iframe"]);
    // The article, if the page marks one; the longest when there are several.
    let part = ["article", "main"].iter().find_map(|t| {
        let mut best: Option<&str> = None;
        let mut at = 0;
        while let Some(i) = find_ci(&s, &format!("<{t}"), at) {
            let e = find_ci(&s, &format!("</{t}"), i).unwrap_or(s.len());
            if best.is_none_or(|b| b.len() < e - i) {
                best = Some(&s[i..e]);
            }
            at = e;
        }
        best.filter(|b| b.matches("<p").count() > 2)
    });
    let part = part.unwrap_or(&s);
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = find_ci(part, "<p", at) {
        let open = i + part[i..].find('>')?;
        at = open + 1;
        if !matches!(part.as_bytes()[i + 2], b'>' | b' ' | b'\n' | b'\t' | b'\r') {
            continue;
        }
        // An unclosed paragraph ends where the next begins.
        let close = find_ci(part, "</p", at).unwrap_or(part.len());
        let next = find_ci(part, "<p ", at).into_iter().chain(find_ci(part, "<p>", at)).min().unwrap_or(part.len());
        let end = close.min(next);
        let t = plain(&part[at..end]);
        if !t.is_empty() {
            out.push(t);
        }
        at = end;
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_three_kinds_of_feed_are_read() {
        let rss = br#"<?xml version="1.0"?><rss xmlns:media="http://search.yahoo.com/mrss/"><channel><title>X</title><item><title>Senate passes &lt;b&gt;bill&lt;/b&gt; &amp;amp; more</title>
            <link>https://example.org/a?x=1&amp;y=2</link><description><![CDATA[<p>It&#8217;s <a href="x">do</a>ne.</p>]]></description><pubDate>Tue, 29 Dec 2026 01:00:00 GMT</pubDate>
            <media:content url="https://example.org/big.jpg" width="4000"/><media:content url="https://example.org/ok.jpg" width="900"/><media:title>no</media:title></item>
            <item><title>Bad link</title><link>http://192.168.1.1/admin</link></item><item><title>Best TV deals: 40% off</title><link>https://example.org/b</link></item></channel></rss>"#;
        let a = parse(rss, 2e9).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!((a[0].title.as_str(), a[0].summary.as_str(), a[0].url.as_str()), ("Senate passes bill & more", "It’s done.", "https://example.org/a?x=1&y=2"));
        assert_eq!((a[0].image.as_deref(), a[0].time), (Some("https://example.org/ok.jpg"), 1798506000.0));
        let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><title>T one</title><link rel="self" href="https://example.org/self"/><link href="https://example.org/1"/>
            <updated>2026-12-29T01:00:00Z</updated><content type="html">&lt;img alt="" src="https://example.org/rss-pixel.png"&gt; &lt;img src="https://example.org/i.png"&gt; Hi</content></entry></feed>"#;
        let a = parse(atom, 2e9).unwrap();
        assert_eq!((a[0].url.as_str(), a[0].image.as_deref()), ("https://example.org/1", Some("https://example.org/i.png")));
        let rdf = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/"><item><title>R</title><link>https://example.org/r</link><dc:date>2030-01-01T00:00:00Z</dc:date></item></rdf:RDF>"#;
        assert_eq!(parse(rdf, 1000.0).unwrap()[0].time, 1000.0);
        assert!(parse(b"<html>Access denied", 0.0).is_none() && parse(b"", 0.0).is_none());
    }

    #[test]
    fn only_public_secure_links() {
        for bad in ["http://example.org", "https://localhost/x", "https://127.0.0.1/", "https://[::1]/", "https://router.lan/", "https://nas/", "file:///etc/passwd", "javascript:alert(1)", "https://example.org:8080/", "https://a@example.org/"] {
            assert_eq!(web_link(bad), None, "{bad}");
        }
        assert!(web_link(" https://example.org/a ").is_some());
    }

    #[test]
    fn an_article_page_becomes_paragraphs() {
        let long = "This sentence is here to make the paragraph long enough to count as text. ".repeat(4);
        let html = format!("<html><nav><p>{long}</p></nav><script>var a='<p>no</p>'</script><article><p class=x>One. {long}</p><p>Sign up for our newsletter</p><figure><p>{long}</p></figure><P>Two&nbsp;<b>b</b>. {long}</P><picture></picture></article></html>");
        let p = paragraphs(&html).unwrap();
        assert_eq!(p.len(), 2);
        assert!(p[0].starts_with("One. This") && p[1].starts_with("Two b. This"));
        let json = format!(r#"<script type="application/ld+json">{{"articleBody": "First é. {long}\n{long} b\n{long} c\n{long} d", "x":1}}</script>"#);
        assert_eq!(paragraphs(&json).unwrap().len(), 4);
        assert_eq!(page_picture(r#"<head><meta content="https://example.org/p.jpg?a=1&amp;b=2" property="og:image"/>"#).as_deref(), Some("https://example.org/p.jpg?a=1&b=2"));
        assert!(paragraphs("<p>Please enable JavaScript to go on.</p>").is_none());
        for odd in ["<p", "<article><p", "<p>é", "<script><p>x", "&#x110000;&;&", "<p>a<p>b</article>", "\"og:image\"", "<\"og:image\" content=>"] {
            let _ = (paragraphs(odd), plain(odd), page_picture(odd));
        }
    }
}
