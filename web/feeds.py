"""RSS/Atom parsing and YouTube live lookup, shared by the news and space modules."""
import email.utils
import functools
import html
import re
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from datetime import datetime, timezone

from core import UA, fetch

ATOM = "{http://www.w3.org/2005/Atom}"
MEDIA = "{http://search.yahoo.com/mrss/}"
DC = "{http://purl.org/dc/elements/1.1/}"
RSS1 = "{http://purl.org/rss/1.0/}"
CONTENT = "{http://purl.org/rss/1.0/modules/content/}encoded"
YT = "{http://www.youtube.com/xml/schemas/2015}"


def text(value, limit=0):
    value = re.sub(r"(?is)<(script|style)\b.*?</\1>", " ", value or "")
    value = html.unescape(re.sub(r"<[^>]+>", " ", value))
    value = re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", value)).strip()
    value = re.sub(r"\s*The post .{5,300} appeared first on .{2,60}$", "", value)  # WordPress footer
    if limit and len(value) > limit:
        value = value[:limit].rsplit(" ", 1)[0].rstrip(" ,.;:") + "…"
    return value


def link(value):
    """Only web links: a feed must not be able to plant a javascript: URL."""
    value = html.unescape((value or "").strip())
    return value if re.match(r"https?://[^\s\"'<>]+$", value) else None


def when(value):
    """Unix time of an RSS or ISO date, or None."""
    value = (value or "").strip()
    if not value:
        return None
    try:
        d = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        try:
            d = email.utils.parsedate_to_datetime(value)
        except (ValueError, TypeError, IndexError):
            return None
    return (d if d.tzinfo else d.replace(tzinfo=timezone.utc)).timestamp()


def _first(node, *tags):
    for tag in tags:
        found = node.find(tag)
        if found is not None and (found.text or "").strip():
            return found.text
    return ""


def _image(item, body):
    best, width = None, -1
    for m in item.iter():
        if m.tag in (MEDIA + "content", MEDIA + "thumbnail", "enclosure"):
            url = link(m.get("url"))
            kind = (m.get("type") or m.get("medium") or "image").lower()
            if not url or not kind.startswith("image"):
                continue
            try:
                w = int(float(m.get("width") or 0))
            except ValueError:
                w = 0
            # Big enough to look sharp, small enough to load fast.
            score = w if w <= 1000 else 1
            if score > width:
                best, width = url, score
    if not best and (m := re.search(r"<img[^>]+src=[\"']([^\"']+)", html.unescape(body or ""))):
        best = link(m[1])
    if best and "b-cdn.net/csz/news/tmb/" in best:
        best = best.replace("/tmb/", "/800a/")  # Phys.org lists a 90 px thumbnail
    return best if best and best.startswith("https://") else None


def parse(data, limit=40):
    if b"<!ENTITY" in data:
        raise ValueError("entity declarations are not accepted")
    root = ET.fromstring(data)
    nodes = list(root.iter("item")) or list(root.iter(RSS1 + "item")) or list(root.iter(ATOM + "entry"))
    out = []
    for n in nodes[:limit * 3]:
        href = _first(n, "link", RSS1 + "link")
        if not href:
            for l in n.findall(ATOM + "link"):
                if l.get("rel", "alternate") == "alternate":
                    href = l.get("href")
        href = link(href)
        title = text(_first(n, "title", RSS1 + "title", ATOM + "title"), 240)
        body = _first(n, "description", RSS1 + "description", ATOM + "summary", CONTENT, ATOM + "content")
        if not href or not title:
            continue
        out.append({
            "title": title, "url": href, "summary": text(body, 260),
            "time": when(_first(n, "pubDate", DC + "date", ATOM + "published", ATOM + "updated")),
            "image": _image(n, body),
        })
    out.sort(key=lambda a: -(a["time"] or 0))
    return out[:limit]


@functools.lru_cache(500)
def size(url):
    """How many bytes a picture has, without downloading it. 0 when the site won't say."""
    try:
        with urllib.request.urlopen(urllib.request.Request(url, method="HEAD", headers={"User-Agent": UA}), timeout=8) as r:
            return int(r.headers.get("Content-Length") or 0)
    except (OSError, ValueError):
        return 0


def feed(url, limit=40):
    return parse(fetch(url), limit)


def google_news(site, limit=40):
    """Headlines of an outlet that has no working feed of its own."""
    q = urllib.parse.quote(f"site:{site} when:2d")
    items = feed(f"https://news.google.com/rss/search?q={q}&hl=en-US&gl=US&ceid=US:en", 100)
    for a in items:
        a["title"] = re.sub(r"\s+[-–|]\s+[^-–|]{2,40}$", "", a["title"])
        a["summary"], a["image"] = "", None
    # Section and topic pages show up in the results too; only keep real headlines.
    items = [a for a in items if len(a["title"]) > 24 and not a["title"].startswith("-")
             and not re.search(r"\| Latest|Latest News|Live Updates and News", a["title"])]
    return items[:limit]


def youtube_live(handle, channel):
    """What a YouTube channel is streaming now, or else its newest videos."""
    page = fetch(f"https://www.youtube.com/@{handle}/live",
                 headers={"Cookie": "SOCS=CAI"}).decode("utf-8", "replace")
    m = re.search(r'<link rel="canonical" href="https://www\.youtube\.com/watch\?v=([\w-]{11})"', page)
    if m and '"isLive":true' in page and '"playableInEmbed":true' in page:
        t = re.search(r"<title>([^<]*)</title>", page)
        title = re.sub(r"\s*-\s*YouTube$", "", html.unescape(t[1])) if t else ""
        return {"live": True, "video": m[1], "title": title, "clips": []}
    root = ET.fromstring(fetch(f"https://www.youtube.com/feeds/videos.xml?channel_id={channel}"))
    clips = []
    for e in root.iter(ATOM + "entry"):
        video = e.findtext(YT + "videoId") or ""
        if re.fullmatch(r"[\w-]{11}", video):
            clips.append({"video": video, "title": text(e.findtext(ATOM + "title"), 160),
                          "time": when(e.findtext(ATOM + "published"))})
    return {"live": False, "video": None, "title": "", "clips": clips[:12]}
