"""Satellite orbits (CelesTrak), launches (Launch Library 2), space news, NASA's
picture of the day and space weather. Positions are computed in the browser."""
import csv
import io
import json
import time

import feeds
from core import HttpError, fetch

GROUPS = {
    "visual": "Brightest", "stations": "Space stations", "starlink": "Starlink", "gps-ops": "GPS",
    "galileo": "Galileo", "weather": "Weather", "science": "Science", "resource": "Earth observation",
    "geo": "Geostationary", "last-30-days": "New this month", "active": "Everything active",
}
FEEDS = {
    "nasa": ("NASA", "https://www.nasa.gov/feed/"),
    "esa": ("ESA", "https://www.esa.int/rssfeed/Our_Activities/Space_Science"),
    "space": ("Space.com", "https://www.space.com/feeds/all"),
    "spacenews": ("SpaceNews", "https://spacenews.com/feed/"),
    "nsf": ("NASASpaceflight", "https://www.nasaspaceflight.com/feed/"),
    "ut": ("Universe Today", "https://www.universetoday.com/feed/"),
    "phys": ("Phys.org", "https://phys.org/rss-feed/space-news/"),
}
STREAMS = {
    "nasa": ("NASA", "NASA", "UCLA_DiR1FfKNvjuUpBHmylQ"),
    "nsf": ("NASASpaceflight", "NASASpaceflight", "UCSUu1lih2RifWkKtDOJdsBA"),
    "spacex": ("SpaceX", "SpaceX", "UCtI0Hodo5o5dUb67FeUjDeA"),
    "esa": ("ESA", "EuropeanSpaceAgency", "UCIBaDdAbGlFDeS33shmlD0A"),
}
FIELDS = ["OBJECT_NAME", "OBJECT_ID", "EPOCH", "MEAN_MOTION", "ECCENTRICITY", "INCLINATION", "RA_OF_ASC_NODE",
          "ARG_OF_PERICENTER", "MEAN_ANOMALY", "NORAD_CAT_ID", "BSTAR", "MEAN_MOTION_DOT", "MEAN_MOTION_DDOT"]


def orbits(group):
    data = fetch(f"https://celestrak.org/NORAD/elements/gp.php?GROUP={group}&FORMAT=csv", timeout=60)
    rows = []
    for r in csv.DictReader(io.StringIO(data.decode("utf-8", "replace"))):
        try:
            rows.append([r["OBJECT_NAME"], r["OBJECT_ID"], r["EPOCH"], *(float(r[f]) for f in FIELDS[3:9]),
                         int(r["NORAD_CAT_ID"]), *(float(r[f]) for f in FIELDS[10:])])
        except (KeyError, ValueError, TypeError):
            continue
    if not rows:
        raise ValueError(data[:120])
    return rows


def launches():
    data = json.loads(fetch("https://ll.thespacedevs.com/2.3.0/launches/upcoming/?limit=30&mode=normal"))
    out = []
    for l in data["results"]:
        mission, pad, image = l.get("mission") or {}, l.get("pad") or {}, l.get("image") or {}
        about = feeds.text(mission.get("description"), 600)
        vids = [v.get("url") for v in l.get("vid_urls") or [] if isinstance(v, dict)]
        out.append({
            "id": l["id"], "name": l["name"], "time": feeds.when(l.get("net")),
            "precision": (l.get("net_precision") or {}).get("name", ""),
            "status": (l.get("status") or {}).get("name", ""),
            "provider": (l.get("launch_service_provider") or {}).get("name", ""),
            "rocket": ((l.get("rocket") or {}).get("configuration") or {}).get("full_name", ""),
            "mission": "" if mission.get("name") == "Unknown Payload" else mission.get("name", ""),
            "about": "" if about.lower().startswith("details tb") else about,
            "orbit": (mission.get("orbit") or {}).get("name", ""),
            "pad": pad.get("name", ""), "site": (pad.get("location") or {}).get("name", ""),
            "map": feeds.link(pad.get("map_url")),
            "image": feeds.link(image.get("thumbnail_url") or image.get("image_url")),
            "photo": None, "original": feeds.link(image.get("image_url")),
            "video": feeds.link(vids[0]) if vids else None,
        })
    # The page shows one large photo, of the next launch. Some originals are 10 MB, so skip those.
    for l in out[:4]:
        original = l["original"]
        if original and 0 < feeds.size(original) < 1_500_000:
            l["photo"] = original
    for l in out:
        del l["original"]
    return out


def picture():
    """NASA's Astronomy Picture of the Day."""
    return feeds.feed("https://apod.com/feed.rss", 3)[0]


def weather():
    """The latest planetary K index: 5 or more is a geomagnetic storm."""
    rows = json.loads(fetch("https://services.swpc.noaa.gov/products/noaa-planetary-k-index.json"))
    rows = [r for r in rows if isinstance(r, dict) and r.get("Kp") is not None][-16:]
    if not rows:
        raise ValueError("no K index")
    return [{"time": feeds.when(r["time_tag"]), "kp": float(r["Kp"])} for r in rows]


def setup(app):
    cache = app.cache

    @app.route("GET", "groups")
    def get_groups(req):
        return {"groups": [{"id": k, "name": v} for k, v in GROUPS.items()]}

    @app.route("GET", "orbits/([a-z0-9-]+)")
    def get_orbits(req, group):
        if group not in GROUPS:
            raise HttpError(404, "Unknown satellite group.")
        # CelesTrak updates every couple of hours and blocks clients that ask more often.
        item = cache.get(f"orbits-{group}", 6 * 3600, lambda: orbits(group), wait=100, retry=3600)
        return {"fields": FIELDS, "rows": item["value"], "at": item["at"], "error": item["error"]}

    @app.route("GET", "launches")
    def get_launches(req):
        item = cache.get("launches", 1800, launches, retry=600)  # 15 requests an hour are free
        now = time.time()
        return {"launches": [l for l in item["value"] if not l["time"] or l["time"] > now - 3600],
                "at": item["at"], "error": item["error"]}

    @app.route("GET", "news")
    def get_news(req):
        force = req.query.get("refresh") == "1"
        out, sources = [], []
        jobs = {sid: cache.want(f"space-{sid}", 1200, lambda u=url: feeds.feed(u, 30), force) for sid, (_, url) in FEEDS.items()}
        done = cache.settle({f"space-{s}": job for s, (_, job) in jobs.items() if job}) if req.query.get("wait") else {}
        for sid, (name, url) in FEEDS.items():
            item, job = jobs[sid]
            if fresh := done.get(f"space-{sid}"):
                item, job = fresh, None
            sources.append({"id": sid, "name": name, "error": item["error"], "loading": job is not None})
            out += [{**a, "source": sid} for a in item["value"] or []]
        out.sort(key=lambda a: -(a["time"] or 0))
        return {"articles": out, "sources": sources, "loading": sum(s["loading"] for s in sources)}

    @app.route("GET", "today")
    def get_today(req):
        out = {}
        for name, ttl, fn in (("picture", 3 * 3600, picture), ("weather", 1800, weather)):
            try:
                out[name] = cache.get(name, ttl, fn, wait=20)["value"]
            except HttpError as e:
                out[name] = None
        return out

    @app.route("GET", "live")
    def get_live(req):
        out = []
        for sid, (name, handle, channel) in STREAMS.items():
            item, job = cache.want(f"live-space-{sid}", 900, lambda h=handle, c=channel: feeds.youtube_live(h, c))
            out.append({"id": sid, "name": name, "now": item["value"], "error": item["error"], "loading": job is not None})
        return {"channels": out, "loading": sum(c["loading"] for c in out)}
